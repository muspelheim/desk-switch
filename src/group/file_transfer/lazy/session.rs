//! Exposes demand-owned files as a native paste session.

use super::super::protocol::{DescriptorKind, Operation};
use super::super::{Command, storage};
use super::{Fetch, Session};
use crate::group::clipboard_files::provider::{NativeResult, PasteSession};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::fs::File;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio::sync::mpsc;

impl Drop for Fetch {
    fn drop(&mut self) {
        let Some(core) = self.core.upgrade() else {
            return;
        };
        // Keep the lazy-state lock while removing the private cache. A new
        // paste for the same offer must either reuse this Fetch or wait until
        // its files have been removed, never race the cleanup.
        let state = core.lazy.lock().unwrap();
        if state
            .fetches
            .get(&self.id)
            .and_then(Weak::upgrade)
            .is_some()
        {
            return;
        }
        let receive = self.state.lock().unwrap().verified.take();
        if let Some(receive) = receive {
            let _ = receive.lock().unwrap().remove_cache();
        }
    }
}

impl Session {
    fn wait(&self, ready: bool) -> Result<Option<Arc<Mutex<storage::Receive>>>> {
        self.wait_cancellable(ready, None)
    }
    fn wait_cancellable(
        &self,
        ready: bool,
        request: Option<&AtomicBool>,
    ) -> Result<Option<Arc<Mutex<storage::Receive>>>> {
        let mut state = self.fetch.state.lock().unwrap();
        loop {
            ensure!(
                !request.is_some_and(|cancel| cancel.load(Ordering::Acquire)),
                "The native file request was cancelled"
            );
            ensure!(
                !self.cancelled.load(Ordering::Acquire) && !state.cancelled,
                "The file transfer was cancelled"
            );
            if let Some(error) = &state.error {
                anyhow::bail!("{error}");
            }
            let core = self
                .fetch
                .core
                .upgrade()
                .context("File sharing has stopped")?;
            ensure!(
                !core.stopping.load(Ordering::Acquire),
                "File sharing has stopped"
            );
            if !state.paused && (!ready || state.verified.is_some()) {
                return Ok(state.verified.clone());
            }
            state = if request.is_some() {
                // Only an active native I/O request polls its external OS
                // cancellation flag. This never schedules UI work.
                self.fetch
                    .changed
                    .wait_timeout(state, Duration::from_millis(100))
                    .unwrap()
                    .0
            } else {
                self.fetch.changed.wait(state).unwrap()
            };
        }
    }
}

impl PasteSession for Session {
    fn id(&self) -> &str {
        &self.id
    }
    fn open_verified(&self, index: usize) -> Result<File> {
        let ready = self.wait(true)?.context("The copied files are not ready")?;
        let file = ready.lock().unwrap().open_verified(index)?;
        Ok(file)
    }
    fn wait_verified(&self) -> Result<()> {
        self.wait(true).map(|_| ())
    }
    fn open_verified_cancellable(&self, index: usize, cancel: &AtomicBool) -> Result<File> {
        let ready = self
            .wait_cancellable(true, Some(cancel))?
            .context("The copied files are not ready")?;
        let file = ready
            .lock()
            .unwrap()
            .open_verified_cancellable(index, cancel)?;
        Ok(file)
    }
    fn wait_verified_cancellable(&self, cancel: &AtomicBool) -> Result<()> {
        self.wait_cancellable(true, Some(cancel)).map(|_| ())
    }
    fn wait_unpaused_cancellable(&self, cancel: &AtomicBool) -> Result<()> {
        self.wait_cancellable(false, Some(cancel)).map(|_| ())
    }
    fn wait_unpaused(&self) -> Result<()> {
        self.wait(false).map(|_| ())
    }
    fn report_read(&self, index: usize, offset: u64, count: usize) -> Result<()> {
        // These bytes have already been supplied to the native consumer. A
        // subsequent Pause must not block recording their actual coverage.
        let remote = self
            .fetch
            .remote
            .upgrade()
            .context("The copied file metadata is unavailable")?;
        let entry = remote
            .description
            .entries
            .get(index)
            .context("Unknown copied file")?;
        let DescriptorKind::File { size } = entry.kind else {
            anyhow::bail!("The copied entry is a folder");
        };
        ensure!(
            offset
                .checked_add(count as u64)
                .is_some_and(|end| end <= size),
            "A native file read exceeded the copied file"
        );
        Ok(())
    }
    fn is_terminal(&self) -> bool {
        self.cancelled.load(Ordering::Acquire) || self.reported.load(Ordering::Acquire) || {
            let state = self.fetch.state.lock().unwrap();
            state.cancelled || state.error.is_some()
        }
    }
    fn can_retry_move(&self) -> bool {
        let state = self.fetch.state.lock().unwrap();
        self.intent.operation == Operation::Move
            && (self.cancelled.load(Ordering::Acquire) || state.cancelled || state.error.is_some())
            && !state.cleanup_started
            && self
                .fetch
                .remote
                .upgrade()
                .is_some_and(|remote| remote.active.load(Ordering::Acquire))
    }
    fn native_complete(&self, result: NativeResult) -> Result<()> {
        if self.reported.load(Ordering::Acquire) {
            return Ok(());
        }
        ensure!(
            !self.reporting.swap(true, Ordering::AcqRel),
            "The native operation result is already being queued"
        );
        struct Reporting<'a>(&'a AtomicBool);
        impl Drop for Reporting<'_> {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _reporting = Reporting(&self.reporting);
        let moving = matches!(result, NativeResult::MoveCommitted { .. });
        if let NativeResult::MoveCommitted { consumer, entries } = &result {
            ensure!(
                self.intent.operation == Operation::Move,
                "Only an explicitly cut selection can move originals"
            );
            consumer.validate()?;
            ensure!(
                self.intent.consumer.as_ref() == Some(consumer),
                "The native Move consumer changed"
            );
            let remote = self
                .fetch
                .remote
                .upgrade()
                .context("The copied file metadata is unavailable")?;
            let indices = entries.iter().copied().collect::<BTreeSet<_>>();
            ensure!(
                indices.len() == entries.len()
                    && indices.into_iter().eq(0..remote.description.entries.len()),
                "A Move must confirm every copied file and folder"
            );
            let state = self.fetch.state.lock().unwrap();
            ensure!(
                state.verified.is_some() && !state.cancelled && state.error.is_none(),
                "The moved files have not been verified"
            );
        }
        if matches!(result, NativeResult::Cancelled | NativeResult::Failed(_)) {
            self.cancelled.store(true, Ordering::Release);
            self.fetch.changed.notify_all();
        }
        let core = self
            .fetch
            .core
            .upgrade()
            .context("File sharing has stopped")?;
        let session = self
            .fetch
            .sessions
            .lock()
            .unwrap()
            .get(&self.id)
            .and_then(Weak::upgrade)
            .context("The native file operation has ended")?;
        let mut state = self.fetch.state.lock().unwrap();
        let already_cleaning = state.cleanup_started;
        if moving {
            ensure!(
                state.cleanup_consumer.as_ref().is_none_or(|consumer| self
                    .intent
                    .consumer
                    .as_ref()
                    == Some(consumer)),
                "Another native consumer already owns this Move"
            );
            state.cleanup_started = true;
            state.cleanup_consumer = self.intent.consumer.clone();
        }
        match core
            .commands
            .try_send(Command::NativeResult(session, result))
        {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(Command::NativeResult(session, result))) => {
                // The bounded service queue is momentarily full. Keep the
                // terminal result for the maintenance tick rather than losing
                // a committed Move or a cancellation.
                core.pending_results
                    .lock()
                    .unwrap()
                    .push_back((session, result));
            }
            Err(error) => {
                if moving && !already_cleaning {
                    state.cleanup_started = false;
                    state.cleanup_consumer = None;
                }
                return Err(anyhow::anyhow!(
                    "The file transfer queue is closed: {error}"
                ));
            }
        }
        self.reported.store(true, Ordering::Release);
        Ok(())
    }
}
