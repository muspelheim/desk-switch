use super::actor::{Actor, actor_plan, event_path, verify_actor_bytes, verify_move_destination};
use super::fixture::{Fixture, check_bound, clipboard_retry, ordinary_dos_path, wait_for};
use super::provider::{Mock, Shape, make_offer};
use crate::group::clipboard_files::provider::{
    CompletionSupport, NativeResult, PublishedOffer, RemoteOffer,
};
use crate::group::clipboard_files::windows as native;
use crate::group::clipboard_files::windows::cloud::paths::joined;
use crate::group::clipboard_files::windows::cloud::publication::{
    publish_at, registered_root, release_registered_root,
};
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::file_transfer::protocol::{DescriptorKind, Operation};
use anyhow::{Context, Result, ensure};
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn raw_clipboard_paths() -> Result<Vec<PathBuf>> {
    let _clipboard = native::Clipboard::open(ptr::null_mut())?;
    // SAFETY: The clipboard is open on this thread for the whole call, because
    // the `Clipboard` guard above holds it open for this thread, so
    // `GetClipboardData` returns the moveable global block that holds the
    // CF_HDROP selection; it stays valid until the clipboard is closed and is
    // locked before it is read.
    let memory = unsafe { native::GetClipboardData(native::CF_HDROP) };
    ensure!(!memory.is_null(), "The real CF_HDROP fixture is missing");
    // SAFETY: `memory` is the non-null moveable global block returned by
    // `GetClipboardData`, and `GlobalSize` only reports the size of that block.
    let size = unsafe { native::GlobalSize(memory) };
    ensure!((native::DROP_HEADER + 2..=native::MAX_METADATA).contains(&size));
    let (_lock, data) = native::Locked::new(memory)?;
    // SAFETY: `data` is the locked global block and `size` is exactly the
    // `GlobalSize` of that same block, so the slice covers exactly the locked
    // allocation and no more; the size was also checked against the accepted
    // metadata limit above, and the `_lock` guard keeps the block locked and
    // alive while the slice is decoded.
    native::decode_drop(unsafe { std::slice::from_raw_parts(data, size) })
}

fn publish_fixture(
    fixture: &mut Fixture,
    name: &str,
    offer: RemoteOffer,
    shared: &Mock,
) -> Result<(Box<dyn PublishedOffer>, Arc<Root>)> {
    let seed = fixture.file(
        &format!("local/{name}.txt"),
        b"A local selection replaced only in disposable CI",
        false,
    )?;
    clipboard_retry(|| native::write(std::slice::from_ref(&seed)))?;
    let expected = fixture.remember_sequence()?;
    let base = fixture.directory(&format!("cache/{name}"))?;
    let binding = clipboard_retry(|| publish_at(offer.clone(), expected, &base))?
        .context("The initial isolated publication unexpectedly lost its clipboard serial")?;
    fixture.remember_sequence()?;
    let root = registered_root(&offer.id).context("The published native root was not retained")?;
    fixture.remember_root(&root)?;
    ensure!(binding.is_current()?);
    ensure!(clipboard_retry(raw_clipboard_paths)? == binding.local_paths());
    let selected =
        clipboard_retry(native::read)?.context("The real file clipboard selection is missing")?;
    ensure!(selected.paths.is_empty() && selected.operation == offer.operation);
    ensure!(Some(selected.sequence) == binding.sequence());
    for entry in &offer.description.entries {
        let path = joined(&root.path, &entry.path);
        check_bound(&fixture.root, &path)?;
        let metadata = fs::symlink_metadata(&path)?;
        match entry.kind {
            DescriptorKind::Directory => {
                ensure!(metadata.is_dir());
                let _ = fs::read_dir(&path)?.collect::<std::io::Result<Vec<_>>>()?;
            }
            DescriptorKind::File { size } => ensure!(metadata.is_file() && metadata.len() == size),
        }
    }
    let previous = binding
        .sequence()
        .context("Missing pre-rewrite clipboard serial")?;
    clipboard_retry(|| native::publish_paths(&binding.local_paths(), None, offer.operation))?
        .context("The identical metadata rewrite was not published")?;
    let rewritten = fixture.remember_sequence()?;
    ensure!(
        rewritten != previous && binding.is_current()?,
        "An identical CF_HDROP rewrite invalidated its metadata binding"
    );
    ensure!(binding.sequence() == Some(rewritten));
    ensure!(
        shared.begins.load(Ordering::Acquire) == 0,
        "Metadata or CF_HDROP started a remote paste"
    );
    if let Some(authority) = shared.source_authority.lock().unwrap().as_ref() {
        ensure!(
            authority.manifest.is_none() && !authority.state.try_exists()?,
            "Metadata prepared source transfer storage"
        );
    }
    fixture.log(&format!("{name}: created placeholders, published and read real CF_HDROP, enumerated metadata; begin=0"))?;
    Ok((binding, root))
}

pub(super) fn run_held_read(fixture: &mut Fixture, cancel: bool) -> Result<()> {
    let name = if cancel {
        "cancel-read"
    } else {
        "retired-read"
    };
    let (offer, shared, files) = make_offer(fixture, name, Operation::Copy, Shape::File, true)?;
    let (binding, root) = publish_fixture(fixture, name, offer.clone(), &shared)?;
    let stale_sequence = binding.sequence().context("Missing publication sequence")?;
    let plan = actor_plan(fixture, name, &root, files)?;
    let mut actor = Actor::spawn(fixture, &plan)?;
    actor.wait_event("ready")?;
    wait_for(
        || Ok(!root.state.opened.lock().unwrap().is_empty()),
        "a metadata-only native handle lease",
    )?;
    ensure!(
        shared.leases.load(Ordering::Acquire) != 0 && shared.begins.load(Ordering::Acquire) == 0
    );

    let newer = fixture.file(
        &format!("local/{name}-newer.txt"),
        b"A newer local clipboard copy",
        false,
    )?;
    clipboard_retry(|| native::write(std::slice::from_ref(&newer)))?;
    let newer_sequence = fixture.remember_sequence()?;
    ensure!(newer_sequence != stale_sequence && !binding.is_current()?);
    drop(binding);
    shared.retired.store(true, Ordering::Release);
    ensure!(!root.state.accepting.load(Ordering::Acquire));
    ensure!(
        offer.provider.lease().is_err(),
        "A retired unpinned provider still accepted a new lease"
    );
    if !cancel {
        let (stale, stale_provider, _) =
            make_offer(fixture, "stale", Operation::Copy, Shape::File, false)?;
        let base = fixture.directory("cache/stale")?;
        ensure!(
            clipboard_retry(|| publish_at(stale.clone(), stale_sequence, &base))?.is_none(),
            "A stale remote publication replaced a newer local copy"
        );
        fixture.remember_rejected_roots(&base, &stale.description)?;
        ensure!(stale_provider.begins.load(Ordering::Acquire) == 0);
        let selection =
            clipboard_retry(native::read)?.context("The newer local copy disappeared")?;
        ensure!(
            selection.paths == [ordinary_dos_path(&newer)] && selection.sequence == newer_sequence
        );
        // SAFETY: The call only reads the clipboard serial number, which must
        // still equal the newer local copy this fixture published; it takes no
        // pointer and needs no open clipboard.
        ensure!(u64::from(unsafe { native::GetClipboardSequenceNumber() }) == newer_sequence);
    }

    ensure!(shared.begins.load(Ordering::Acquire) == 0);
    actor.signal("go")?;
    wait_for(
        || {
            Ok(shared.begins.load(Ordering::Acquire) == 1
                && shared.waiting.load(Ordering::Acquire) != 0)
        },
        "actual native Read to reach the provider read gate",
    )?;
    ensure!(shared.reads.lock().unwrap().is_empty());
    ensure!(
        !event_path(&plan.control, "done")?.try_exists()?,
        "The native read bypassed the paused provider"
    );
    if cancel {
        shared.terminal.store(true, Ordering::Release);
    }
    shared.release();
    actor.wait_event("done")?;
    ensure!(
        shared.begins.load(Ordering::Acquire) == 1,
        "One native consumer started multiple paste sessions"
    );
    if cancel {
        ensure!(shared.reads.lock().unwrap().is_empty());
    } else {
        ensure!(!shared.reads.lock().unwrap().is_empty());
        fixture.remember(&plan.destination.join("copied.bin"))?;
    }
    ensure!(
        !shared
            .results
            .lock()
            .unwrap()
            .iter()
            .any(|result| matches!(result, NativeResult::MoveCommitted { .. }))
    );
    let intents = shared.intents.lock().unwrap();
    ensure!(
        intents.len() == 1
            && intents[0].operation == Operation::Copy
            && intents[0].completion == CompletionSupport::Unavailable
    );
    ensure!(
        intents[0]
            .consumer
            .as_ref()
            .is_some_and(|consumer| consumer.process_id == actor.child.id())
    );
    drop(intents);
    actor.finish(fixture)?;
    shared.verify_originals()?;
    fixture.log(&format!("{name}: external handle pinned before retirement; metadata begin=0; real read begin=1; paused read {}; originals retained", if cancel { "cancelled" } else { "resumed and matched source digest" }))?;
    Ok(())
}

pub(super) fn run_move(fixture: &mut Fixture, rename: bool) -> Result<()> {
    let name = if rename { "rename-tree" } else { "copy-delete" };
    let shape = if rename { Shape::Tree } else { Shape::Pair };
    let (offer, shared, files) = make_offer(fixture, name, Operation::Move, shape, false)?;
    let (binding, root) = publish_fixture(fixture, name, offer.clone(), &shared)?;
    let plan = actor_plan(fixture, name, &root, files)?;
    let mut actor = Actor::spawn(fixture, &plan)?;
    if !rename {
        // A CLI filesystem consumer has no Explorer folder view. This is an
        // explicitly injected, PID-bound test capability for the real fixture
        // destination; it is not evidence of Explorer's automatic capture.
        *root.state.test_destination.lock().unwrap() =
            Some((actor.child.id(), plan.destination.clone()));
    }
    actor.wait_event("ready")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 0 && shared.reads.lock().unwrap().is_empty());
    actor.signal("go")?;
    if !rename {
        actor.wait_event("first-deleted")?;
        ensure!(
            !shared.assert_committed(offer.description.entries.len(), actor.child.id())?,
            "A partial native batch was committed"
        );
        actor.signal("delete-rest")?;
    }
    actor.wait_event("done")?;
    wait_for(
        || shared.assert_committed(offer.description.entries.len(), actor.child.id()),
        "a full native Move completion receipt",
    )?;
    ensure!(shared.begins.load(Ordering::Acquire) == 1);
    let intents = shared.intents.lock().unwrap();
    ensure!(
        intents.len() == 1
            && intents[0].operation == Operation::Move
            && intents[0].completion == CompletionSupport::Reported
    );
    if rename {
        ensure!(intents[0].destination.is_some());
    }
    drop(intents);
    if rename {
        fixture.remember(&plan.destination)?;
        for components in &plan.directories {
            let path = joined(&plan.destination, &components[1..]);
            fixture.remember(&path)?;
        }
        for file in &plan.files {
            let path = joined(&plan.destination, &file.path[1..]);
            verify_actor_bytes(&path, file)?;
            fixture.remember(&path)?;
        }
    } else {
        for file in &plan.files {
            let path = plan
                .destination
                .join(file.path.last().context("Missing native file name")?);
            verify_actor_bytes(&path, file)?;
            fixture.remember(&path)?;
        }
    }
    for path in &plan.selected {
        ensure!(
            !path.try_exists()?,
            "Native Move left its source placeholder behind"
        );
    }
    shared.verify_originals()?;
    let removed_root = root.path.clone();
    // For these successful Moves the root contains only its ownership marker.
    // Cleanup removes that directory only after successful disconnect and
    // unregister; disappearance is stronger evidence than a dropped Rust Arc.
    drop(binding);
    release_registered_root(&root);
    drop(root);
    wait_for(
        || Ok(!removed_root.try_exists()?),
        "the Move provider to disconnect, unregister, and remove its empty root",
    )?;
    actor.signal("provider-removed")?;
    actor.wait_event("target-reread")?;
    verify_move_destination(&plan)?;
    actor.finish(fixture)?;
    shared.finalize_sources(fixture)?;
    fixture.log(&format!("{name}: native filesystem operation committed all {} entries once; begin=1; destination re-read after provider disconnect/unregister; bound source cleanup returned actual native Recycle Bin receipts", offer.description.entries.len()))?;
    Ok(())
}

pub(super) fn run_native_range_cancel(fixture: &mut Fixture) -> Result<()> {
    let (offer, shared, files) =
        make_offer(fixture, "native-cancel", Operation::Copy, Shape::File, true)?;
    let (binding, root) = publish_fixture(fixture, "native-cancel", offer, &shared)?;
    let plan = actor_plan(fixture, "native-cancel", &root, files.clone())?;
    let mut actor = Actor::spawn(fixture, &plan)?;
    actor.wait_event("ready")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 0);
    actor.signal("go")?;
    wait_for(
        || {
            Ok(shared.begins.load(Ordering::Acquire) == 1
                && shared.waiting.load(Ordering::Acquire) != 0)
        },
        "a native read paused inside its cancellable provider",
    )?;
    let cancellation = root
        .state
        .requests
        .lock()
        .unwrap()
        .values()
        .next()
        .map(|request| request.cancelled.clone())
        .context("The pending native range has no cancellation token")?;
    let retry_plan = actor_plan(fixture, "native-retry", &root, files)?;
    let mut retry = Actor::spawn(fixture, &retry_plan)?;
    retry.wait_event("ready")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 1);
    retry.signal("go")?;
    wait_for(
        || Ok(shared.begins.load(Ordering::Acquire) == 2),
        "a second consumer to hold an independent pending native request",
    )?;
    actor.abort_pending_read(fixture)?;
    // Do not release the pause gate and do not cancel the shared mock session.
    // Native I/O cancellation must free this request's worker and file lock.
    wait_for(
        || {
            Ok(cancellation.load(Ordering::Acquire)
                && !root
                    .state
                    .requests
                    .lock()
                    .unwrap()
                    .values()
                    .any(|request| Arc::ptr_eq(&request.cancelled, &cancellation))
                && shared.waiting.load(Ordering::Acquire) != 0)
        },
        "native cancellation to release a paused Work slot",
    )?;
    ensure!(*shared.paused.lock().unwrap() && !shared.terminal.load(Ordering::Acquire));
    ensure!(shared.reads.lock().unwrap().is_empty());
    shared.verify_originals()?;
    shared.release();
    retry.wait_event("done")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 2 && !shared.terminal.load(Ordering::Acquire));
    fixture.remember(&retry_plan.destination.join("copied.bin"))?;
    retry.finish(fixture)?;
    shared.verify_originals()?;
    drop(binding);
    fixture.log("native-cancel: terminated one actual blocked external read while two consumers were pending; its request and file lock released while the other paused consumer stayed live and subsequently read matching bytes")?;
    Ok(())
}

pub(super) fn run_tiny_read_delete(fixture: &mut Fixture) -> Result<()> {
    let (offer, shared, files) = make_offer(
        fixture,
        "partial-delete",
        Operation::Move,
        Shape::File,
        false,
    )?;
    // This negative case has no source-cleanup grant. A content read or failed
    // native Delete may not prepare or consume source cleanup authority.
    drop(shared.source_authority.lock().unwrap().take());
    let (binding, root) = publish_fixture(fixture, "partial-delete", offer, &shared)?;
    let plan = actor_plan(fixture, "partial-delete", &root, files)?;
    let mut actor = Actor::spawn(fixture, &plan)?;
    *root.state.test_destination.lock().unwrap() =
        Some((actor.child.id(), plan.destination.clone()));
    actor.wait_event("ready")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 0);
    actor.signal("go")?;
    actor.wait_event("done")?;
    ensure!(shared.begins.load(Ordering::Acquire) == 1 && !shared.reads.lock().unwrap().is_empty());
    wait_for(
        || {
            Ok(shared
                .results
                .lock()
                .unwrap()
                .iter()
                .any(|result| matches!(result, NativeResult::Failed(_))))
        },
        "the native Delete callback to report its rejected destination",
    )?;
    ensure!(
        !shared
            .results
            .lock()
            .unwrap()
            .iter()
            .any(|result| matches!(result, NativeResult::MoveCommitted { .. })),
        "A tiny read and failed Delete authorized source cleanup"
    );
    ensure!(
        event_path(&plan.control, "delete-denied")?.try_exists()?
            || event_path(&plan.control, "delete-finished")?.try_exists()?
    );
    shared.verify_originals()?;
    actor.finish(fixture)?;
    drop(binding);
    fixture.log("partial-delete: one-byte external read plus cache Delete with no committed destination produced Failed and no MoveCommitted/source cleanup; originals retained")?;
    Ok(())
}
