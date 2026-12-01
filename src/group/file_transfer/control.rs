//! Coordinates pause, resume, and cancellation between transfer peers.

use super::jobs::save;
use super::protocol::{Origin, Packet};
use super::{ClipboardEvent, Core, Direction, Job, Phase, RETRY, lazy, storage, transport};
use anyhow::{Result, ensure};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

pub(super) async fn cancel_job(core: Arc<Core>, job: Arc<Job>, tell_peer: bool) -> Result<()> {
    let _finalizer = job.move_finalizer.lock().await;
    let record = job.record.lock().unwrap().clone();
    ensure!(
        !lazy::cleanup_started(&core, &record.view.id)
            && (record.native_move.is_none() || record.move_outcome.is_some()),
        "The native Move has finished; its originals are being finalized"
    );
    if record.view.phase == Phase::Completed && record.offer.is_none() {
        if record.view.origin == Origin::Clipboard && record.view.direction == Direction::Receiving
        {
            job.cancel.store(true, Ordering::Release);
            {
                let mut r = job.record.lock().unwrap();
                r.view.clipboard_pending = false;
                r.view.clipboard_skipped = true;
            }
            core.clipboard_event(ClipboardEvent::Cancel(record.view.id));
            save(core.clone(), job.clone()).await?;
        }
        return Ok(());
    }
    job.cancel.store(true, Ordering::Release);
    job.cancelled.notify_waiters();
    job.pause_changed.notify_all();
    lazy::release_move_claim(&core, &record);
    job.record.lock().unwrap().move_grant = None;
    if record.view.direction == Direction::Receiving && record.view.origin == Origin::Clipboard {
        core.clipboard_event(ClipboardEvent::Cancel(record.view.id.clone()));
    }
    core.phase(&job, Phase::Cancelled, None);
    save(core.clone(), job.clone()).await?;
    if record.view.direction == Direction::Receiving {
        let c = core.clone();
        let workspace = record.workspace.clone();
        let source = record.view.peer.clone();
        let export = record.export.clone();
        tokio::task::spawn_blocking(move || {
            storage::remember_cancel(&c.dir, &workspace, &source, &export)
        })
        .await??;
    }
    if !job.running.load(Ordering::Acquire)
        && record.view.direction == Direction::Receiving
        && let Some(manifest) = record.manifest.clone()
    {
        let base = core.receive_base(&record);
        let peer = record.view.peer.clone();
        let workspace = record.workspace.clone();
        let cleaned = tokio::task::spawn_blocking(move || {
            match storage::Receive::open(&base, manifest.clone(), &peer, &workspace) {
                Ok(mut receive) => receive.cancel(),
                Err(error) => {
                    storage::Receive::cleanup_cancelled(&base, &manifest, &peer, &workspace)
                        .or(Err(error))
                }
            }
        })
        .await;
        if matches!(cleaned, Ok(Ok(()))) {
            job.cleaned.store(true, Ordering::Release);
        }
    } else if !job.running.load(Ordering::Acquire) {
        job.cleaned.store(true, Ordering::Release);
    }
    job.cleaning.store(false, Ordering::Release);
    if tell_peer {
        queue_control(core.clone(), job.clone(), true);
    }
    Ok(())
}

async fn control(core: Arc<Core>, job: Arc<Job>, cancel: bool) -> Result<()> {
    let r = job.record.lock().unwrap().clone();
    ensure!(
        core.allowed(
            &r.workspace,
            &r.view.peer,
            if cancel { Origin::Send } else { r.view.origin }
        ),
        "The computer is no longer authorized for this file transfer"
    );
    let address = core.address(&r.view.peer)?;
    let mut pipe = transport::connect(address, &core.identity, &r.view.peer, &r.workspace).await?;
    pipe.send(&if cancel {
        Packet::CancelTransfer { id: r.export }
    } else {
        Packet::Resume { id: r.export }
    })
    .await?;
    ensure!(
        matches!(pipe.receive().await?, Packet::Queued),
        "The other computer could not resume the file transfer"
    );
    if cancel {
        job.record.lock().unwrap().cancel_notified = true;
        save(core.clone(), job).await?;
    }
    Ok(())
}
pub(super) fn queue_control(core: Arc<Core>, job: Arc<Job>, cancel: bool) {
    if job.control_running.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async move {
        let result = control(core.clone(), job.clone(), cancel).await;
        *job.retry.lock().unwrap() = Instant::now() + RETRY;
        job.control_running.store(false, Ordering::Release);
        if let Err(error) = result
            && !cancel
        {
            core.phase(&job, Phase::Paused, Some(format!("{error:#}")));
            let _ = save(core, job).await;
        }
    });
}

/// Cancel persists its marker before looking up a job; registration inserts the
/// job before checking again. Whichever side runs first therefore observes the
/// other, including an Offer that was already in flight before cancellation.
pub(super) async fn reject_cancelled_registration(core: Arc<Core>, job: Arc<Job>) -> Result<bool> {
    let record = job.record.lock().unwrap().clone();
    let c = core.clone();
    let cancelled = tokio::task::spawn_blocking(move || {
        storage::was_cancelled(&c.dir, &record.workspace, &record.view.peer, &record.export)
    })
    .await??;
    if cancelled
        || job.cancel.load(Ordering::Acquire)
        || job.record.lock().unwrap().view.phase == Phase::Cancelled
    {
        if cancelled {
            job.record.lock().unwrap().cancel_notified = true;
        }
        cancel_job(core, job, false).await?;
        return Ok(true);
    }
    core.check(&job)?;
    Ok(false)
}
