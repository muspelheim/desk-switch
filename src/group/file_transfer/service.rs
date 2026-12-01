//! Exposes file transfer commands and snapshots to the desktop and clipboard.

use super::protocol::Origin;
use super::runtime::run;
use super::{
    ACTIVE, ClipboardEvent, Command, Core, Direction, FileEvent, MAX_JOBS, PORT, Phase, Service,
    Transfer, TrustSnapshot, job_id, lazy, new_id, protocol, validate_job_id,
};
use crate::config;
use crate::group::clipboard::Clipboard;
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{Semaphore, mpsc, watch};

pub(super) fn listener(port: u16) -> std::io::Result<std::net::TcpListener> {
    crate::listen::wildcard_tcp(port, 8)
}
impl Service {
    pub fn start(dir: PathBuf, ctx: egui::Context) -> Result<Self> {
        let downloads = dirs::download_dir()
            .context("The Downloads folder is unavailable")?
            .join("Desk Switch");
        Self::start_at(dir, downloads, PORT, ctx)
    }
    pub(super) fn start_at(
        dir: PathBuf,
        downloads: PathBuf,
        port: u16,
        ctx: egui::Context,
    ) -> Result<Self> {
        let listener = listener(port).context("Could not open the file transfer connection")?;
        let identity = config::load_identity(&dir)?;
        // Native clipboard handles cannot survive a process restart. Drop any
        // private cache left by a crash; user-visible Downloads bundles are
        // never stored here.
        let _ = std::fs::remove_dir_all(dir.join("file-transfer/native-cache"));
        let (commands, receiver) = mpsc::channel(64);
        let core = Arc::new(Core {
            dir,
            downloads,
            identity,
            trust: Mutex::new(TrustSnapshot::default()),
            jobs: Mutex::new(BTreeMap::new()),
            clipboard: Mutex::new(VecDeque::new()),
            latest: Mutex::new(None),
            wake_desktop: Box::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT)),
            slots: Arc::new(Semaphore::new(ACTIVE)),
            prepare: Arc::new(Semaphore::new(1)),
            stopping: AtomicBool::new(false),
            error: Mutex::new(None),
            notice: Mutex::new(None),
            collected: Mutex::new(BTreeSet::new()),
            garbage: Mutex::new(Vec::new()),
            reservations: Mutex::new(BTreeMap::new()),
            events: Mutex::new(VecDeque::new()),
            lazy: Mutex::new(lazy::State::default()),
            pending_results: Mutex::new(VecDeque::new()),
            commands: commands.clone(),
        });
        let (trust, updates) = watch::channel(TrustSnapshot::default());
        let (stop, stopping) = watch::channel(false);
        let worker = core.clone();
        std::thread::Builder::new()
            .name("Desk Switch file transfers".into())
            .spawn(move || {
                let result = crate::runtime().and_then(|runtime| {
                    runtime.block_on(run(worker.clone(), listener, receiver, updates, stopping))
                });
                if let Err(error) = result {
                    *worker.error.lock().unwrap() =
                        Some(format!("File transfers stopped: {error:#}"));
                    worker.wake();
                }
            })?;
        Ok(Self {
            core,
            commands,
            trust,
            stop,
        })
    }
    /// Supply only the majority-committed workspace roster, never pending invites.
    pub fn update(&self, mut trust: TrustSnapshot) {
        let valid = trust.own == config::hex(&self.core.identity.public)
            && (16..=128).contains(&trust.workspace_id.len())
            && trust
                .workspace_id
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b'-')
            && trust.peers.len() <= 128
            && trust.peers.iter().all(|(key, peer)| {
                key != &trust.own
                    && crate::group::model::valid_key(key).is_ok()
                    && peer.address.port() != 0
                    && !peer.address.ip().is_unspecified()
                    && !peer.address.ip().is_multicast()
            });
        if !valid {
            trust = TrustSnapshot::default();
        }
        self.trust.send_if_modified(|current| {
            let same = current.workspace_id == trust.workspace_id
                && current.own == trust.own
                && current.clipboard_enabled == trust.clipboard_enabled
                && current.peers.len() == trust.peers.len()
                && current.peers.iter().all(|(key, value)| {
                    trust
                        .peers
                        .get(key)
                        .is_some_and(|v| v.address == value.address && v.online == value.online)
                });
            if same {
                false
            } else {
                *current = trust;
                true
            }
        });
    }
    pub fn send(&self, target: String, paths: Vec<PathBuf>) -> Result<String> {
        let trust = self.trust.borrow();
        ensure!(
            trust.peers.contains_key(&target),
            "Choose a trusted workspace computer before sending files"
        );
        ensure!(
            !paths.is_empty()
                && paths.len() <= protocol::MAX_ENTRIES
                && paths.iter().all(|p| p.is_absolute()),
            "Choose files or folders to send"
        );
        {
            let jobs = self.core.jobs.lock().unwrap();
            ensure!(
                jobs.len() < MAX_JOBS
                    || jobs.values().any(|job| {
                        matches!(
                            job.record.lock().unwrap().view.phase,
                            Phase::Completed | Phase::Cancelled
                        ) && !job.running.load(Ordering::Acquire)
                    }),
                "The file transfer queue is full"
            );
        }
        let id = new_id()?;
        let handle = job_id(&id, &target);
        self.commands
            .try_send(Command::Send { id, target, paths })
            .context("The file transfer queue is full")?;
        Ok(handle)
    }
    pub fn cancel(&self, id: &str) -> Result<()> {
        validate_job_id(id)?;
        ensure!(
            !lazy::cleanup_started(&self.core, id),
            "The native Move has finished; its originals are being finalized"
        );
        if let Some(job) = self.core.jobs.lock().unwrap().get(id) {
            let r = job.record.lock().unwrap();
            ensure!(
                r.native_move.is_none() || r.move_outcome.is_some(),
                "The native Move has finished; its originals are being finalized"
            );
            if r.view.phase != Phase::Completed
                || (r.view.direction == Direction::Receiving && r.view.origin == Origin::Clipboard)
            {
                job.cancel.store(true, Ordering::Release);
                job.cancelled.notify_waiters();
                job.pause_changed.notify_all();
            }
        }
        self.commands
            .try_send(Command::Cancel(id.into()))
            .context("The file transfer queue is full")?;
        Ok(())
    }
    pub fn pause(&self, id: &str) -> Result<()> {
        validate_job_id(id)?;
        if let Some(job) = self.core.jobs.lock().unwrap().get(id) {
            let r = job.record.lock().unwrap();
            ensure!(
                !r.view.phase.terminal(),
                "The file transfer is no longer active"
            );
        }
        self.commands
            .try_send(Command::Pause(id.into()))
            .context("The file transfer queue is full")?;
        Ok(())
    }
    pub fn resume(&self, id: &str) -> Result<()> {
        validate_job_id(id)?;
        if let Some(job) = self.core.jobs.lock().unwrap().get(id) {
            let r = job.record.lock().unwrap();
            ensure!(
                r.manifest.is_some() || (r.offer.is_some() && r.view.paste.is_some()),
                "Choose the files or folders again to retry preparation"
            );
            ensure!(
                r.view.phase != Phase::Cancelled,
                "A cancelled transfer cannot be resumed; send the files again"
            );
            ensure!(
                !job.cancel.load(Ordering::Acquire),
                "Paste or send the files again to retry this cancelled native operation"
            );
        }
        self.commands
            .try_send(Command::Resume(id.into()))
            .context("The file transfer queue is full")?;
        Ok(())
    }
    pub fn snapshot(&self) -> Vec<Transfer> {
        let jobs = self.core.jobs.lock().unwrap();
        let mut views = jobs
            .values()
            .map(|job| {
                let r = job.record.lock().unwrap();
                (r.created, r.view.clone())
            })
            .collect::<Vec<_>>();
        views.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.cmp(&b.1.id)));
        views.into_iter().map(|(_, view)| view).collect()
    }
    pub fn take_events(&self) -> Vec<FileEvent> {
        self.core.events.lock().unwrap().drain(..).collect()
    }
    pub fn can_resume(&self, id: &str) -> bool {
        self.core.jobs.lock().unwrap().get(id).is_some_and(|job| {
            let r = job.record.lock().unwrap();
            (r.manifest.is_some() || (r.offer.is_some() && r.view.paste.is_some()))
                && !job.cancel.load(Ordering::Acquire)
                && matches!(r.view.phase, Phase::Paused | Phase::Failed)
        })
    }
    pub fn error(&self) -> Option<String> {
        self.core.error.lock().unwrap().clone()
    }
    /// Non-fatal clipboard/share feedback for the Transfers surface. A missing
    /// or offline peer must not disable file sharing for the whole workspace.
    pub fn take_notice(&self) -> Option<String> {
        self.core.notice.lock().unwrap().take()
    }
    /// Called by the existing clipboard tick. Native publication is acknowledged
    /// only after all files verify and the clipboard worker accepts the reservation.
    pub fn clipboard(&self, clipboard: &Clipboard) {
        for selection in clipboard.poll_files() {
            let _ = self.commands.try_send(Command::CopiedSelection(selection));
        }
        let events = self
            .core
            .clipboard
            .lock()
            .unwrap()
            .drain(..)
            .collect::<Vec<_>>();
        for event in events {
            match event {
                ClipboardEvent::Begin(id) => clipboard.begin_files(id),
                ClipboardEvent::Ready(id, paths) => clipboard.receive_files(id, paths),
                ClipboardEvent::Cancel(id) => clipboard.cancel_files(id),
                ClipboardEvent::Offer(offer) => clipboard.receive_offer(offer),
            }
        }
        for (id, ready) in clipboard.files_ready() {
            let _ = self.commands.try_send(Command::ClipboardReady(id, ready));
        }
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.core.stopping.store(true, Ordering::Release);
        lazy::stop(&self.core);
        self.stop.send_replace(true);
    }
}
