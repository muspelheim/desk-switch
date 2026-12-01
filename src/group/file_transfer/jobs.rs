//! Owns transfer records, admission limits, and restart recovery.

use super::connection::RetryLater;
use super::protocol::{Origin, Stamp};
use super::{
    ClipboardEvent, Command, Core, Direction, Job, MAX_JOBS, PasteStage, PauseReason, Phase,
    Record, job_id, lazy, millis, protocol, storage, validate_job_id,
};
use crate::config;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub(super) struct IncomingReservation {
    core: Arc<Core>,
    id: String,
}
impl Drop for IncomingReservation {
    fn drop(&mut self) {
        self.core.reservations.lock().unwrap().remove(&self.id);
    }
}
pub(super) fn reserve_incoming(
    core: &Arc<Core>,
    id: &str,
    total: u64,
) -> Result<Option<IncomingReservation>> {
    let mut pending = core.reservations.lock().unwrap();
    if pending.contains_key(id) {
        return Err(RetryLater("Waiting for another file transfer to finish").into());
    }
    let mut sizes = {
        let jobs = core.jobs.lock().unwrap();
        if jobs.get(id).is_some_and(|job| {
            matches!(
                job.record.lock().unwrap().view.phase,
                Phase::Completed | Phase::Cancelled
            )
        }) {
            return Ok(None);
        }
        jobs.iter()
            .filter_map(|(key, job)| {
                let r = job.record.lock().unwrap();
                (r.view.direction == Direction::Receiving
                    && key != id
                    && !matches!(r.view.phase, Phase::Completed | Phase::Cancelled))
                .then_some((key.clone(), r.view.total))
            })
            .collect::<BTreeMap<_, _>>()
    };
    for (key, size) in pending.iter() {
        sizes
            .entry(key.clone())
            .and_modify(|v| *v = (*v).max(*size))
            .or_insert(*size);
    }
    let used = sizes
        .values()
        .try_fold(0_u64, |sum, value| sum.checked_add(*value))
        .unwrap_or(u64::MAX);
    ensure!(
        used.checked_add(total)
            .is_some_and(|sum| sum <= protocol::MAX_TOTAL),
        "The incoming file transfers exceed the 64 GiB staging limit"
    );
    pending.insert(id.into(), total);
    Ok(Some(IncomingReservation {
        core: core.clone(),
        id: id.into(),
    }))
}

impl Core {
    pub(super) fn receive_base(&self, record: &Record) -> PathBuf {
        if record.offer.is_some() && record.view.paste.is_some() {
            self.dir.join("file-transfer/native-cache")
        } else {
            self.downloads.clone()
        }
    }
    pub(super) fn wake(&self) {
        (self.wake_desktop)();
    }
    pub(super) fn note(&self, message: impl Into<String>) {
        *self.notice.lock().unwrap() = Some(message.into());
        self.wake();
    }
    /// Native callbacks must not lose their terminal result when the bounded
    /// command queue is busy. Retry queued results from the maintenance tick.
    pub(super) fn flush_pending_results(&self) {
        let mut pending = self.pending_results.lock().unwrap();
        while let Some((session, result)) = pending.pop_front() {
            match self
                .commands
                .try_send(Command::NativeResult(session, result))
            {
                Ok(()) => {}
                Err(mpsc::error::TrySendError::Full(Command::NativeResult(session, result))) => {
                    pending.push_front((session, result));
                    break;
                }
                Err(_) => break,
            }
        }
    }
    pub(super) fn allowed(&self, workspace: &str, peer: &str, origin: Origin) -> bool {
        let trust = self.trust.lock().unwrap();
        !self.stopping.load(Ordering::Acquire)
            && trust.workspace_id == workspace
            && trust.peers.contains_key(peer)
            && (origin != Origin::Clipboard || trust.clipboard_enabled)
    }
    pub(super) fn check(&self, job: &Job) -> Result<()> {
        ensure!(
            !job.cancel.load(Ordering::Acquire),
            "The file transfer was cancelled"
        );
        let record = job.record.lock().unwrap();
        if record.user_paused || record.peer_paused {
            return Err(RetryLater("The file transfer is paused").into());
        }
        if self.stopping.load(Ordering::Acquire)
            || self.trust.lock().unwrap().workspace_id.is_empty()
        {
            return Err(RetryLater("The workspace membership is temporarily unavailable").into());
        }
        ensure!(
            self.allowed(
                &record.workspace,
                &record.view.peer,
                if record.offer.is_some() && record.view.paste.is_some() {
                    Origin::Send
                } else {
                    record.view.origin
                }
            ),
            "The computer is no longer authorized for this file transfer"
        );
        Ok(())
    }
    pub(super) fn phase(&self, job: &Job, phase: Phase, error: Option<String>) {
        let mut r = job.record.lock().unwrap();
        let phase =
            if (r.user_paused || r.peer_paused) && !phase.terminal() && r.native_move.is_none() {
                Phase::Paused
            } else {
                phase
            };
        r.view.phase = phase;
        r.view.error = error;
        r.view.pause_reason = if phase == Phase::Paused {
            Some(if r.user_paused {
                PauseReason::User
            } else if r.peer_paused {
                PauseReason::Peer
            } else {
                PauseReason::Connection
            })
        } else {
            None
        };
        if let Some(paste) = &mut r.view.paste {
            paste.stage = match phase {
                Phase::Preparing => PasteStage::Preparing,
                Phase::Connecting | Phase::Transferring => PasteStage::Receiving,
                Phase::Paused => PasteStage::Paused,
                Phase::Verifying => PasteStage::Verifying,
                Phase::Completed => paste.stage,
                Phase::Cancelled => PasteStage::Cancelled,
                Phase::Failed => PasteStage::Failed,
            };
        }
        let id = r.view.id.clone();
        drop(r);
        if matches!(phase, Phase::Cancelled | Phase::Failed) {
            lazy::failed(
                self,
                &id,
                job.record
                    .lock()
                    .unwrap()
                    .view
                    .error
                    .clone()
                    .unwrap_or_else(|| "The file transfer was cancelled".into()),
                phase == Phase::Cancelled,
            );
        }
        self.wake();
    }
    pub(super) fn progress(&self, job: &Job, bytes: u64) {
        job.record.lock().unwrap().view.bytes = bytes;
        let mut last = job.last_wake.lock().unwrap();
        if last.elapsed() >= Duration::from_millis(250) {
            *last = Instant::now();
            self.wake();
        }
    }
    pub(super) fn clipboard_event(&self, event: ClipboardEvent) {
        let mut queue = self.clipboard.lock().unwrap();
        if queue.len() >= 64 {
            queue.pop_front();
        }
        queue.push_back(event);
        drop(queue);
        self.wake();
    }
    pub(super) fn insert(&self, record: Record) -> Result<Arc<Job>> {
        self.prune();
        let mut jobs = self.jobs.lock().unwrap();
        ensure!(jobs.len() < MAX_JOBS, "The file transfer queue is full");
        ensure!(
            !jobs.contains_key(&record.view.id),
            "This file transfer is already registered"
        );
        let job = Arc::new(Job::new(record));
        let id = job.record.lock().unwrap().view.id.clone();
        jobs.insert(id, job.clone());
        drop(jobs);
        self.wake();
        Ok(job)
    }
    fn prune(&self) {
        let protected = lazy::protected_jobs(self);
        let removed = {
            let mut jobs = self.jobs.lock().unwrap();
            let mut terminal = jobs
                .iter()
                .filter_map(|(id, job)| {
                    let r = job.record.lock().unwrap();
                    ((matches!(r.view.phase, Phase::Completed | Phase::Cancelled)
                        || (r.view.phase == Phase::Failed
                            && r.manifest.is_none()
                            && r.cancel_notified))
                        && !r.view.clipboard_pending
                        && !protected.contains(id)
                        && !(r.native_move.is_some() && r.move_outcome.is_none())
                        && !(r.view.phase == Phase::Cancelled
                            && (!r.cancel_notified
                                || (r.view.direction == Direction::Receiving
                                    && !job.cleaned.load(Ordering::Acquire))))
                        && !job.running.load(Ordering::Acquire))
                    .then_some((r.created, id.clone()))
                })
                .collect::<Vec<_>>();
            terminal.sort();
            let keep = 32_usize;
            let count = terminal.len().saturating_sub(keep);
            terminal
                .into_iter()
                .take(count)
                .filter_map(|(_, id)| jobs.remove(&id).map(|job| (id, job)))
                .collect::<Vec<_>>()
        };
        for (id, job) in removed {
            let export = job.record.lock().unwrap().export.clone();
            self.garbage.lock().unwrap().push((id, export));
        }
    }
    pub(super) fn collect_export(&self, id: &str) {
        let removable = {
            let jobs = self.jobs.lock().unwrap();
            !jobs.values().any(|job| {
                let r = job.record.lock().unwrap();
                r.export == id
                    && r.view.direction == Direction::Sending
                    && (!matches!(r.view.phase, Phase::Completed | Phase::Cancelled)
                        || (r.native_move.is_some() && r.move_outcome.is_none())
                        || job.running.load(Ordering::Acquire))
            })
        };
        let collect = removable && self.collected.lock().unwrap().insert(id.into());
        if collect && storage::Export::discard(&self.dir, id).is_err() {
            self.collected.lock().unwrap().remove(id);
        }
    }
    pub(super) fn reap(&self) {
        self.prune();
        let garbage = self.garbage.lock().unwrap().drain(..).collect::<Vec<_>>();
        for (id, export) in garbage {
            self.collect_export(&export);
            if validate_job_id(&id).is_ok() {
                let _ = std::fs::remove_file(
                    self.dir
                        .join("file-transfer/jobs")
                        .join(format!("{id}.json")),
                );
            }
            let referenced = self
                .jobs
                .lock()
                .unwrap()
                .values()
                .any(|job| job.record.lock().unwrap().export == export);
            if !referenced {
                self.collected.lock().unwrap().remove(&export);
            }
        }
    }
    pub(super) fn save(&self, job: &Job) -> Result<()> {
        let _guard = job.persist.lock().unwrap();
        let record = job.record.lock().unwrap().clone();
        validate_job_id(&record.view.id)?;
        config::write_atomic(
            &self
                .dir
                .join("file-transfer/jobs")
                .join(format!("{}.json", record.view.id)),
            &serde_json::to_string(&record)?,
        )
    }
    pub(super) fn address(&self, peer: &str) -> Result<SocketAddr> {
        let mut address = self
            .trust
            .lock()
            .unwrap()
            .peers
            .get(peer)
            .context("The computer is no longer a trusted workspace member")?
            .address;
        address.set_port(
            address
                .port()
                .checked_add(1)
                .context("Invalid file transfer port")?,
        );
        Ok(address)
    }
    pub(super) fn stamp(&self, author: &str) -> Stamp {
        let mut latest = self.latest.lock().unwrap();
        let stamp = Stamp {
            counter: millis().max(latest.as_ref().map_or(0, |s| s.counter.saturating_add(1))),
            author: author.into(),
        };
        *latest = Some(stamp.clone());
        stamp
    }
}
pub(super) async fn save(core: Arc<Core>, job: Arc<Job>) -> Result<()> {
    tokio::task::spawn_blocking(move || core.save(&job)).await?
}

pub(super) async fn load(core: Arc<Core>) -> Result<()> {
    tokio::task::spawn_blocking(move || {
        let root = core.dir.join("file-transfer/jobs");
        if !root.exists() {
            return Ok(());
        }
        for entry in std::fs::read_dir(root)?.take(MAX_JOBS * 8) {
            let entry = entry?;
            let metadata = entry.file_type()?;
            if !metadata.is_file() || entry.metadata()?.len() > 8 * 1024 * 1024 {
                continue;
            }
            let Ok(mut record) = serde_json::from_slice::<Record>(&std::fs::read(entry.path())?)
            else {
                continue;
            };
            if validate_job_id(&record.view.id).is_err()
                || entry.file_name() != std::ffi::OsString::from(format!("{}.json", record.view.id))
                || protocol::valid_id(&record.export).is_err()
                || record.view.id != job_id(&record.export, &record.view.peer)
                || record
                    .manifest
                    .as_ref()
                    .is_some_and(|m| m.id != record.export || m.validate().is_err())
            {
                continue;
            }
            record.view.clipboard_ready = false;
            record.view.clipboard_pending = false;
            record.view.clipboard_skipped = record.view.phase == Phase::Completed
                && record.view.origin == Origin::Clipboard
                && record.view.direction == Direction::Receiving;
            if !record.view.phase.terminal() {
                record.view.phase =
                    if record.view.direction == Direction::Sending && record.manifest.is_none() {
                        Phase::Failed
                    } else {
                        Phase::Paused
                    };
                record.view.error =
                    Some("The transfer will resume when the other computer reconnects".into());
                if record.view.origin == Origin::Clipboard && record.offer.is_none() {
                    // 0.7 queued clipboard exports were created merely by Copy.
                    // Upgrading must not turn that old metadata into new intent.
                    record.user_paused = true;
                    record.view.pause_reason = Some(PauseReason::User);
                    record.view.error = Some(
                        "Choose Resume to continue this saved transfer, or paste the files again"
                            .into(),
                    );
                }
            }
            if record.view.direction == Direction::Sending {
                record.view.paths.clear();
                if record.manifest.is_none() {
                    let _ = storage::Export::discard(&core.dir, &record.export);
                    record.view.error = Some(
                        "Source preparation was interrupted. Choose the files or folders again"
                            .into(),
                    );
                }
            }
            let _ = core.insert(record);
        }
        Ok::<_, anyhow::Error>(())
    })
    .await?
}
