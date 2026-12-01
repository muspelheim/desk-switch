//! Authorize and reconcile an explicit native Move against verified receipts.
use crate::group::clipboard_files::provider::{NativeConsumer, NativeResult};
use crate::group::clipboard_files::windows::cloud::callbacks::Request;
use crate::group::clipboard_files::windows::cloud::hydration::cancellable_lock;
use crate::group::clipboard_files::windows::cloud::move_target::{
    branch, verified_branch, verify_cached_file,
};
use crate::group::clipboard_files::windows::cloud::paths::{attributes, joined, normalized};
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::cloud::state::{MoveReceipt, State};
use crate::group::clipboard_files::windows::cloud::worker::{Keepalive, Work};
use crate::group::clipboard_files::windows::cloud::{NATIVE_DEADLINE, STATUS_FAILED, STATUS_OK};
use crate::group::file_transfer::protocol::{DescriptorKind, Operation};
use anyhow::{Context, Result, bail, ensure};
use std::fs;
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::CloudFilters::{
    CF_HYDRATE_FLAG_NONE, CF_OPERATION_TYPE_ACK_DELETE, CF_OPERATION_TYPE_ACK_RENAME,
};

pub(super) fn monitor_move(root: &Arc<Root>) {
    if root.state.monitor_running.swap(true, Ordering::AcqRel) {
        return;
    }
    let root = root.clone();
    thread::spawn(move || {
        loop {
            thread::park_timeout(Duration::from_millis(250));
            let state = &root.state;
            let expired = {
                let mut pending = state.moves.lock().unwrap();
                let keys = pending
                    .iter()
                    .filter_map(|(key, receipt)| {
                        (receipt.session.is_terminal()
                            || receipt.created.elapsed() >= NATIVE_DEADLINE)
                            .then_some(*key)
                    })
                    .collect::<Vec<_>>();
                keys.into_iter()
                    .filter_map(|key| pending.remove(&key))
                    .collect::<Vec<_>>()
            };
            for receipt in expired {
                if !receipt.session.is_terminal() {
                    let _ = receipt.session.native_complete(NativeResult::Failed(
                        "The native Move did not confirm completion; originals were retained"
                            .into(),
                    ));
                }
            }
            let idle =
                state.busy.load(Ordering::Acquire) == 0 && state.opened.lock().unwrap().is_empty();
            if idle && state.native_activity.lock().unwrap().elapsed() >= NATIVE_DEADLINE {
                let abandoned = state
                    .sessions
                    .lock()
                    .unwrap()
                    .values()
                    .filter(|session| !session.handle.is_terminal())
                    .map(|session| session.handle.clone())
                    .collect::<Vec<_>>();
                for session in abandoned {
                    let _ = session.native_complete(NativeResult::Failed(
                        "The native consumer did not complete Move; originals were retained".into(),
                    ));
                }
            }
            state.release_idle_sessions();
            // Serialize the handoff with State::session so a new session cannot
            // miss its watchdog between this empty check and flag reset.
            let sessions = state.sessions.lock().unwrap();
            if sessions.is_empty() && state.moves.lock().unwrap().is_empty() {
                state.monitor_running.store(false, Ordering::Release);
                break;
            }
        }
    });
}

struct ExplicitHydration<'a> {
    state: &'a State,
    entries: Vec<usize>,
    consumer: NativeConsumer,
}
impl Drop for ExplicitHydration<'_> {
    fn drop(&mut self) {
        let mut explicit = self.state.explicit.lock().unwrap();
        for entry in &self.entries {
            if explicit.get(entry) == Some(&self.consumer) {
                explicit.remove(entry);
            }
        }
    }
}
fn prepare_move(work: &Work, request: &Request, target: Option<PathBuf>) -> Result<()> {
    let state = &work.root.state;
    let rename = target.is_some();
    ensure!(
        state.offer.operation == Operation::Move
            && !request.self_process
            && !state.tearing_down.load(Ordering::Acquire),
        "This is not an external Cut operation"
    );
    let consumer = request
        .consumer
        .clone()
        .context("The native Move consumer is unknown")?;
    let entries = branch(&state.offer.description, request.index);
    if target.is_none() {
        let reads = state.consumer_reads.lock().unwrap();
        for index in &entries {
            if let DescriptorKind::File { size } = state.offer.description.entries[*index].kind {
                ensure!(
                    size == 0
                        || reads
                            .get(&(consumer.process_id, consumer.started, *index))
                            .is_some_and(|coverage| coverage.covers(size)),
                    "This native consumer did not read the complete file; originals were retained"
                );
            }
        }
    }
    let kind = if target.is_some() {
        CF_OPERATION_TYPE_ACK_RENAME
    } else {
        CF_OPERATION_TYPE_ACK_DELETE
    };
    let session = state.session(
        request,
        target
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned()),
    )?;
    if rename {
        let folder = state
            .sessions
            .lock()
            .unwrap()
            .get(&(consumer.process_id, consumer.started))
            .and_then(|session| session.destination.clone());
        if let (Some(folder), Some(target)) = (folder, target.as_ref()) {
            let mut actual = target.clone();
            for _ in 0..state.offer.description.entries[request.index].path.len() {
                actual.pop();
            }
            if normalized(&actual) != normalized(&folder) {
                state.ambiguous.store(true, Ordering::Release);
                bail!("The native Move destination changed; originals were retained");
            }
        }
    }
    let target = if rename {
        target
    } else {
        let folder = state.sessions.lock().unwrap().get(&(consumer.process_id, consumer.started))
            .and_then(|session| session.destination.clone())
            .context("The actual Move destination is unknown; files may be copied but originals were retained")?;
        Some(joined(
            &folder,
            &state.offer.description.entries[request.index].path,
        ))
    };
    let _keepalive = Keepalive::start(work, request, Some((kind, session.clone())));
    let _move_lock = cancellable_lock(&state.move_lock, &work.cancelled)?;
    work.check()?;
    ensure!(
        !session.is_terminal() && !state.ambiguous.load(Ordering::Acquire),
        "The native Move has ended; originals were retained"
    );
    session.wait_verified_cancellable(&work.cancelled)?;
    if rename {
        // Same-volume Explorer Move can rename a dehydrated placeholder without
        // a single ReadFile. Materialize every child before acknowledging the
        // out-of-root rename, while the shell still waits for this operation.
        let hydration = ExplicitHydration {
            state,
            entries: entries.clone(),
            consumer: consumer.clone(),
        };
        for index in &entries {
            if let DescriptorKind::File { size } = state.offer.description.entries[*index].kind {
                work.check()?;
                state
                    .explicit
                    .lock()
                    .unwrap()
                    .insert(*index, consumer.clone());
                if size != 0 {
                    let path = state.path(&work.root, *index);
                    let (file, current) = attributes(&path)?;
                    let expected = *state
                        .identities
                        .lock()
                        .unwrap()
                        .get(index)
                        .context("Unknown native Move file")?;
                    ensure!(
                        current.file == expected.file && current.volume == expected.volume,
                        "The native Move file identity changed"
                    );
                    // SAFETY: `file` owns the live placeholder handle returned by
                    // `attributes`, so it stays valid for the call, and the null overlapped
                    // pointer selects the synchronous form, so no completion state has to outlive
                    // the call.
                    unsafe {
                        state.api.hydrate_placeholder(
                            HANDLE(file.as_raw_handle()),
                            0,
                            -1,
                            CF_HYDRATE_FLAG_NONE,
                            None,
                        )
                    }?;
                }
            }
        }
        drop(hydration);
    }
    let entries = verified_branch(work, request.index, None, &session, true)?;
    work.check()?;
    ensure!(
        !session.is_terminal(),
        "The native Move was cancelled; originals were retained"
    );
    let receipt = MoveReceipt {
        index: request.index,
        entries,
        consumer,
        target,
        session,
        rename,
        created: Instant::now(),
    };
    state
        .moves
        .lock()
        .unwrap()
        .insert((request.file, request.key), receipt);
    if let Err(error) = state.ack_action(request, kind, STATUS_OK) {
        state
            .moves
            .lock()
            .unwrap()
            .remove(&(request.file, request.key));
        return Err(error);
    }
    Ok(())
}
pub(super) fn start_move(root: Arc<Root>, request: Request, target: Option<PathBuf>) -> Result<()> {
    let kind = if target.is_some() {
        CF_OPERATION_TYPE_ACK_RENAME
    } else {
        CF_OPERATION_TYPE_ACK_DELETE
    };
    let work = match Work::start(root.clone(), &request) {
        Ok(work) => work,
        Err(_) => return root.state.ack_action(&request, kind, STATUS_FAILED),
    };
    thread::spawn(move || {
        if let Err(error) = prepare_move(&work, &request, target) {
            let _ = work.root.state.ack_action(&request, kind, STATUS_FAILED);
            if let Some(consumer) = &request.consumer
                && let Some(session) = work
                    .root
                    .state
                    .sessions
                    .lock()
                    .unwrap()
                    .get(&(consumer.process_id, consumer.started))
            {
                let _ = session.handle.native_complete(NativeResult::Failed(format!(
                    "{error}; originals were retained"
                )));
            }
        }
    });
    Ok(())
}

fn finish_move(work: &Work, request: &Request, receipt: MoveReceipt) -> Result<()> {
    let state = &work.root.state;
    ensure!(
        request.consumer.as_ref() == Some(&receipt.consumer)
            && !state.ambiguous.load(Ordering::Acquire)
            && !receipt.session.is_terminal(),
        "The native Move completion is ambiguous; originals were retained"
    );
    if let Some(target) = &receipt.target {
        // Completion is a native success receipt. For an out-of-root rename we
        // additionally prove the selected tree now exists at its actual target.
        verified_branch(
            work,
            receipt.index,
            Some(target),
            &receipt.session,
            receipt.rename,
        )?;
    }
    if let Some(target) = &receipt.target {
        let prefix = state.offer.description.entries[receipt.index].path.len();
        let mut destinations = state.destinations.lock().unwrap();
        for index in &receipt.entries {
            destinations.insert(
                *index,
                (
                    joined(
                        target,
                        &state.offer.description.entries[*index].path[prefix..],
                    ),
                    receipt.rename,
                ),
            );
        }
    }
    let mut moved = state.moved.lock().unwrap();
    moved.extend(receipt.entries);
    if moved.len() == state.offer.description.entries.len() {
        let entries = moved.iter().copied().collect();
        drop(moved);
        // Earlier targets can be edited while later files are still copying.
        // Recheck the complete destination batch immediately before the single
        // remote source-cleanup receipt, not just each hydration or deletion.
        let destinations = state.destinations.lock().unwrap().clone();
        for (index, descriptor) in state.offer.description.entries.iter().enumerate() {
            let (path, original_identity) = destinations
                .get(&index)
                .context("A native Move target is unconfirmed")?;
            if matches!(descriptor.kind, DescriptorKind::Directory) {
                ensure!(
                    fs::symlink_metadata(path)?.is_dir(),
                    "A native Move destination folder changed"
                );
            } else {
                verify_cached_file(work, index, path, &receipt.session, *original_identity)?;
            }
        }
        receipt
            .session
            .native_complete(NativeResult::MoveCommitted {
                consumer: receipt.consumer,
                entries,
            })?;
        state.move_done.store(true, Ordering::Release);
    }
    Ok(())
}
pub(super) fn complete_move(root: Arc<Root>, request: Request, rename: bool) -> Result<()> {
    if request.self_process || root.state.tearing_down.load(Ordering::Acquire) {
        return Ok(());
    }
    let Some(receipt) = root
        .state
        .moves
        .lock()
        .unwrap()
        .remove(&(request.file, request.key))
    else {
        return Ok(());
    };
    if receipt.rename != rename || request.consumer.as_ref() != Some(&receipt.consumer) {
        return Ok(());
    }
    let work = Work::start(root, &request)?;
    thread::spawn(move || {
        let session = receipt.session.clone();
        if let Err(error) = finish_move(&work, &request, receipt) {
            let _ = session.native_complete(NativeResult::Failed(format!(
                "{error}; originals were retained"
            )));
        }
    });
    Ok(())
}
