//! Track active native consumers, requests and verified data per registered root.
use crate::group::clipboard_files::provider::{
    CompletionSupport, DemandProvider, NativeConsumer, PasteIntent, PasteSession, RemoteOffer,
};
use crate::group::clipboard_files::windows::cloud::callbacks::Request;
use crate::group::clipboard_files::windows::cloud::hydration::cancellable_lock;
use crate::group::clipboard_files::windows::cloud::move_transaction::monitor_move;
use crate::group::clipboard_files::windows::cloud::paths::{Identity, identity, joined};
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::cloud_api::Api;
use crate::group::file_transfer::protocol::{DescriptorKind, Operation};
use anyhow::{Context, Result, bail, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

pub(super) struct Opened {
    pub(super) count: usize,
    pub(super) lease: Arc<dyn DemandProvider>,
}
pub(super) struct Session {
    pub(super) handle: Arc<dyn PasteSession>,
    pub(super) consumer: NativeConsumer,
    pub(super) destination: Option<PathBuf>,
}
pub(super) struct PinnedSource {
    pub(super) file: File,
    pub(super) identity: Identity,
}
#[derive(Clone)]
pub(super) struct MoveReceipt {
    pub(super) index: usize,
    pub(super) entries: Vec<usize>,
    pub(super) consumer: NativeConsumer,
    pub(super) target: Option<PathBuf>,
    pub(super) session: Arc<dyn PasteSession>,
    pub(super) rename: bool,
    pub(super) created: Instant,
}
pub(super) struct ActiveRequest {
    pub(super) cancelled: Arc<AtomicBool>,
    pub(super) range: Option<(u64, u64)>,
    pub(super) consumer: Option<NativeConsumer>,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Coverage(Vec<(u64, u64)>);
impl Coverage {
    #[cfg(test)]
    pub(super) fn ranges(&self) -> &[(u64, u64)] {
        &self.0
    }

    pub(super) fn add(&mut self, offset: u64, count: u64, size: u64) -> Result<()> {
        let end = offset
            .checked_add(count)
            .context("Native file read overflow")?;
        ensure!(end <= size, "Native file read exceeded its file");
        if count == 0 {
            return Ok(());
        }
        let mut ranges = self.0.clone();
        ranges.push((offset, end));
        ranges.sort_unstable();
        let mut merged: Vec<(u64, u64)> = Vec::new();
        for (start, end) in ranges {
            if let Some(last) = merged.last_mut().filter(|last| start <= last.1) {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        ensure!(merged.len() <= 1024, "Too many disjoint native file reads");
        self.0 = merged;
        Ok(())
    }
    pub(super) fn covers(&self, size: u64) -> bool {
        size == 0 || self.0.as_slice() == [(0, size)]
    }
}
pub(super) struct State {
    pub(super) offer: RemoteOffer,
    pub(super) api: Arc<Api>,
    pub(super) token: Vec<u8>,
    pub(super) owner: Mutex<Weak<Root>>,
    pub(super) connection: AtomicI64,
    pub(super) root_identity: Identity,
    pub(super) identities: Mutex<BTreeMap<usize, Identity>>,
    pub(super) verified: Mutex<BTreeMap<usize, Identity>>,
    pub(super) hydrated: Mutex<BTreeMap<usize, Coverage>>,
    pub(super) consumer_reads: Mutex<BTreeMap<(u32, u64, usize), Coverage>>,
    pub(super) requests: Mutex<BTreeMap<(i64, i64), ActiveRequest>>,
    pub(super) file_locks: Vec<Mutex<()>>,
    pub(super) pinned: Vec<Mutex<Option<PinnedSource>>>,
    pub(super) opened: Mutex<BTreeMap<(i64, u32, u64), Opened>>,
    pub(super) sessions: Mutex<BTreeMap<(u32, u64), Session>>,
    pub(super) explicit: Mutex<BTreeMap<usize, NativeConsumer>>,
    pub(super) moves: Mutex<BTreeMap<(i64, i64), MoveReceipt>>,
    pub(super) moved: Mutex<BTreeSet<usize>>,
    pub(super) destinations: Mutex<BTreeMap<usize, (PathBuf, bool)>>,
    pub(super) accepting: AtomicBool,
    pub(super) tearing_down: AtomicBool,
    pub(super) busy: AtomicUsize,
    pub(super) initialized: AtomicBool,
    pub(super) ambiguous: AtomicBool,
    pub(super) move_blocked: AtomicBool,
    pub(super) move_done: AtomicBool,
    pub(super) monitor_running: AtomicBool,
    pub(super) native_activity: Mutex<Instant>,
    #[cfg(test)]
    pub(super) test_destination: Mutex<Option<(u32, PathBuf)>>,
    pub(super) move_lock: Mutex<()>,
}

impl State {
    pub(super) fn capture_destination(&self, process: u32) -> Option<PathBuf> {
        #[cfg(test)]
        if std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && std::env::var("DESK_SWITCH_NATIVE_CLIPBOARD_TEST").as_deref() == Ok("1")
            && let Some((expected, path)) = self.test_destination.lock().unwrap().as_ref()
            && *expected == process
        {
            return Some(path.clone());
        }
        super::super::destination::capture(process)
    }
    pub(super) fn source<'a>(
        &'a self,
        index: usize,
        session: &Arc<dyn PasteSession>,
        cancelled: &AtomicBool,
    ) -> Result<MutexGuard<'a, Option<PinnedSource>>> {
        let mut pinned = cancellable_lock(&self.pinned[index], cancelled)?;
        if pinned.is_none() {
            let file = session.open_verified_cancellable(index, cancelled)?;
            let identity = identity(&file)?;
            *pinned = Some(PinnedSource { file, identity });
        }
        let source = pinned.as_ref().unwrap();
        ensure!(
            identity(&source.file)? == source.identity,
            "The verified transfer cache changed"
        );
        Ok(pinned)
    }
    pub(super) fn release_idle_sessions(&self) {
        if self.busy.load(Ordering::Acquire) != 0 {
            return;
        }
        let mut sessions = self.sessions.lock().unwrap();
        let opened = self.opened.lock().unwrap();
        sessions.retain(|key, session| {
            let handles = opened
                .keys()
                .any(|(_, id, started)| (*id, *started) == *key);
            let terminal = session.handle.is_terminal();
            if !handles
                && terminal
                && self.offer.operation == Operation::Move
                && (!session.handle.can_retry_move() || !self.moved.lock().unwrap().is_empty())
            {
                self.move_blocked.store(true, Ordering::Release);
            }
            retain_native_session(self.offer.operation, handles, terminal)
        });
        drop(sessions);
        drop(opened);
        self.moves
            .lock()
            .unwrap()
            .retain(|_, receipt| receipt.created.elapsed() < Duration::from_secs(60));
    }
    pub(super) fn file_size(&self, index: usize) -> Result<u64> {
        match self.offer.description.entries[index].kind {
            DescriptorKind::File { size } => Ok(size),
            DescriptorKind::Directory => bail!("The native request is a folder"),
        }
    }
    pub(super) fn path(&self, root: &Root, index: usize) -> PathBuf {
        joined(&root.path, &self.offer.description.entries[index].path)
    }
    pub(super) fn session(
        &self,
        request: &Request,
        destination: Option<String>,
    ) -> Result<Arc<dyn PasteSession>> {
        let consumer = request
            .consumer
            .clone()
            .context("The native file consumer could not be identified")?;
        let key = (consumer.process_id, consumer.started);
        let mut sessions = self.sessions.lock().unwrap();
        if self.offer.operation == Operation::Move {
            ensure!(
                !self.move_blocked.load(Ordering::Acquire),
                "This Cut operation has ended; cut the files again"
            );
            if sessions.keys().any(|existing| *existing != key) {
                self.ambiguous.store(true, Ordering::Release);
            }
            ensure!(
                !self.ambiguous.load(Ordering::Acquire),
                "The Cut selection has multiple consumers; originals were retained"
            );
        }
        if let Some(existing) = sessions.get(&key) {
            ensure!(
                existing.consumer == consumer,
                "The native file operation identity changed"
            );
            ensure!(
                !existing.handle.is_terminal(),
                "This native file operation has ended"
            );
            return Ok(existing.handle.clone());
        }
        let lease = {
            let opened = self.opened.lock().unwrap();
            let identities = self.identities.lock().unwrap();
            opened
                .iter()
                .find_map(|((file, process, started), opened)| {
                    if (*process, *started) != key {
                        return None;
                    }
                    let authority = identities
                        .iter()
                        .find_map(|(index, identity)| (identity.file == *file).then_some(*index))?;
                    let entry = &self.offer.description.entries[authority];
                    let requested = &self.offer.description.entries[request.index];
                    let permits = authority == request.index
                        || (matches!(entry.kind, DescriptorKind::Directory)
                            && requested.path.starts_with(&entry.path));
                    permits.then(|| opened.lease.clone())
                })
        };
        ensure!(
            self.accepting.load(Ordering::Acquire) || lease.is_some(),
            "The copied file selection has been replaced"
        );
        let provider = match lease {
            Some(provider) => provider,
            None => self.offer.provider.lease()?,
        };
        // Capture before begin emits PasteStarted and focuses our progress
        // window. Unknown Explorer folders never become guessed destinations.
        let folder = self.capture_destination(consumer.process_id);
        let handle = provider.begin(PasteIntent {
            operation: self.offer.operation,
            completion: if self.offer.operation == Operation::Move {
                CompletionSupport::Reported
            } else {
                CompletionSupport::Unavailable
            },
            destination: destination.or_else(|| {
                folder
                    .as_ref()
                    .map(|path| path.to_string_lossy().into_owned())
            }),
            consumer: Some(consumer.clone()),
        })?;
        sessions.insert(
            key,
            Session {
                handle: handle.clone(),
                consumer,
                destination: folder,
            },
        );
        *self.native_activity.lock().unwrap() = Instant::now();
        if self.offer.operation == Operation::Move
            && let Some(root) = self.owner.lock().unwrap().upgrade()
        {
            monitor_move(&root);
        }
        Ok(handle)
    }
}

pub(super) fn retain_native_session(operation: Operation, handles: bool, terminal: bool) -> bool {
    handles || (operation == Operation::Move && !terminal)
}
