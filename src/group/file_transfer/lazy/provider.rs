//! Opens native paste sessions and binds them to their remote offer.

use super::super::protocol::{Operation, Origin};
use super::super::{
    Command, Direction, FileEvent, PasteStage, PasteView, Phase, Record, Transfer, job_id, millis,
    new_id,
};
use super::fetch::failed;
use super::{Fetch, FetchState, Lease, OFFER_GRACE, Provider, Session};
use crate::group::clipboard_files::provider::{
    CompletionSupport, DemandProvider, PasteIntent, PasteSession,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(core) = self.core.upgrade() {
            let _ = core.commands.try_send(Command::ReleaseLease {
                offer: self.remote.id.clone(),
                peer: self.remote.peer.clone(),
                lease: self.id.clone(),
            });
        }
    }
}

impl DemandProvider for Provider {
    fn lease(&self) -> Result<Arc<dyn DemandProvider>> {
        let core = self.core.upgrade().context("File sharing has stopped")?;
        ensure!(
            core.allowed(&self.remote.workspace, &self.remote.peer, Origin::Clipboard),
            "This computer is no longer trusted for shared files"
        );
        if let Some(lease) = &self.lease {
            return Ok(Arc::new(Self {
                core: self.core.clone(),
                remote: self.remote.clone(),
                lease: Some(lease.clone()),
            }));
        }
        let within_grace = self
            .remote
            .retired
            .lock()
            .unwrap()
            .is_some_and(|retired| retired.elapsed() < OFFER_GRACE);
        ensure!(
            self.remote.active.load(Ordering::Acquire) || within_grace,
            "These copied files are no longer available. Copy them again."
        );
        let lease = Arc::new(Lease {
            id: new_id()?,
            core: self.core.clone(),
            remote: self.remote.clone(),
            refreshed: Mutex::new(Instant::now()),
        });
        core.commands
            .try_send(Command::AcquireLease {
                offer: self.remote.id.clone(),
                peer: self.remote.peer.clone(),
                lease: lease.id.clone(),
            })
            .context("The file transfer queue is full")?;
        core.lazy
            .lock()
            .unwrap()
            .leases
            .insert(lease.id.clone(), Arc::downgrade(&lease));
        Ok(Arc::new(Self {
            core: self.core.clone(),
            remote: self.remote.clone(),
            lease: Some(lease),
        }))
    }

    fn begin(&self, intent: PasteIntent) -> Result<Arc<dyn PasteSession>> {
        let core = self.core.upgrade().context("File sharing has stopped")?;
        ensure!(
            core.allowed(&self.remote.workspace, &self.remote.peer, Origin::Clipboard),
            "This computer is no longer trusted for shared files"
        );
        ensure!(
            intent.operation == self.remote.operation,
            "The copied file operation has changed"
        );
        ensure!(
            self.lease.is_some() || self.remote.active.load(Ordering::Acquire),
            "These copied files are no longer available. Copy them again."
        );
        if intent.operation == Operation::Move {
            intent
                .consumer
                .as_ref()
                .context("The native Move consumer is unavailable")?
                .validate()?;
        }
        let mut current = self.remote.fetch.lock().unwrap();
        let reusable = current
            .as_ref()
            .filter(|fetch| {
                let state = fetch.state.lock().unwrap();
                !state.cancelled && state.error.is_none()
            })
            .cloned();
        let (fetch, start) = if let Some(fetch) = reusable {
            (fetch, false)
        } else {
            let wire = new_id()?;
            let id = job_id(&wire, &self.remote.peer);
            let reports_completion = intent.operation == Operation::Move
                || intent.completion == CompletionSupport::Reported;
            let record = Record {
                workspace: self.remote.workspace.clone(),
                export: wire.clone(),
                stamp: Some(self.remote.stamp.clone()),
                created: millis(),
                manifest: None,
                cancel_notified: false,
                user_paused: false,
                peer_paused: false,
                offer: Some(self.remote.id.clone()),
                operation: self.remote.operation,
                native_move: None,
                move_binding: None,
                move_outcome: None,
                move_grant: None,
                view: Transfer {
                    id: id.clone(),
                    peer: self.remote.peer.clone(),
                    direction: Direction::Receiving,
                    origin: Origin::Clipboard,
                    name: self.remote.description.name.clone(),
                    phase: Phase::Preparing,
                    bytes: 0,
                    total: self.remote.description.total,
                    files: self.remote.description.entries.len() as u32,
                    error: None,
                    paths: vec![],
                    clipboard_ready: false,
                    clipboard_pending: false,
                    clipboard_skipped: false,
                    paste: Some(PasteView {
                        operation: intent.operation,
                        stage: PasteStage::Preparing,
                        destination: intent.destination.clone(),
                        reports_completion,
                    }),
                    pause_reason: None,
                    current_name: None,
                    recovery_paths: vec![],
                },
            };
            core.insert(record)?;
            let fetch = Arc::new(Fetch {
                id: id.clone(),
                wire,
                core: Arc::downgrade(&core),
                remote: Arc::downgrade(&self.remote),
                state: Mutex::new(FetchState {
                    verified: None,
                    error: None,
                    paused: false,
                    cancelled: false,
                    cleanup_started: false,
                    cleanup_consumer: None,
                }),
                changed: Condvar::new(),
                sessions: Mutex::new(BTreeMap::new()),
                lease: self
                    .lease
                    .as_ref()
                    .map_or_else(|| new_id().unwrap_or_default(), |lease| lease.id.clone()),
            });
            {
                let mut state = core.lazy.lock().unwrap();
                state.fetches.retain(|_, fetch| fetch.strong_count() > 0);
                state.fetches.insert(id.clone(), Arc::downgrade(&fetch));
            }
            *current = Some(fetch.clone());
            // Registration precedes the event, so GUI snapshot lookup is safe.
            core.events
                .lock()
                .unwrap()
                .push_back(FileEvent::PasteStarted { id });
            core.wake();
            (fetch, true)
        };
        let session = Arc::new(Session {
            id: new_id()?,
            fetch: fetch.clone(),
            intent,
            cancelled: AtomicBool::new(false),
            reported: AtomicBool::new(false),
            reporting: AtomicBool::new(false),
            _lease: self.lease.clone(),
        });
        {
            let mut sessions = fetch.sessions.lock().unwrap();
            sessions.retain(|_, session| session.strong_count() > 0);
            ensure!(
                sessions.len() < 256,
                "Too many copied file readers are open"
            );
            sessions.insert(session.id.clone(), Arc::downgrade(&session));
        }
        if start && let Err(error) = core.commands.try_send(Command::NativeBegin(fetch.clone())) {
            failed(
                &core,
                &fetch.id,
                "The file transfer queue is full".into(),
                false,
            );
            let job = core.jobs.lock().unwrap().get(&fetch.id).cloned();
            if let Some(job) = job {
                core.phase(
                    &job,
                    Phase::Failed,
                    Some("The file transfer queue is full".into()),
                );
            }
            return Err(error).context("The file transfer queue is full");
        }
        Ok(session)
    }
}
