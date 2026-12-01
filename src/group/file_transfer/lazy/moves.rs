//! Applies native results and completes receiver-side Move requests.

use super::super::control::cancel_job;
use super::super::jobs::save;
use super::super::protocol::{Operation, Packet};
use super::super::{Core, Job, PasteStage, PauseReason, Phase, RETRY, Record, new_id, protocol};
use super::{MoveReceipt, Session, pipe};
use crate::group::clipboard_files::provider::NativeResult;
use anyhow::{Context, Result, ensure};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Instant;

pub(in crate::group::file_transfer) fn release_move_claim(core: &Core, record: &Record) {
    if record.native_move.is_some() {
        return;
    }
    let offer = record
        .offer
        .as_ref()
        .and_then(|id| core.lazy.lock().unwrap().locals.get(id).cloned());
    if let Some(offer) = offer {
        let mut claim = offer.move_claim.lock().unwrap();
        if claim
            .as_ref()
            .is_some_and(|(peer, wire)| peer == &record.view.peer && wire == &record.export)
        {
            *claim = None;
        }
    }
}

pub(in crate::group::file_transfer) async fn native_result(
    core: Arc<Core>,
    session: Arc<Session>,
    result: NativeResult,
) -> Result<()> {
    let job = core
        .jobs
        .lock()
        .unwrap()
        .get(&session.fetch.id)
        .cloned()
        .context("The native file transfer is no longer available")?;
    match result {
        NativeResult::Cancelled | NativeResult::Failed(_) => {
            if session.fetch.state.lock().unwrap().cleanup_started {
                return Ok(());
            }
            let another = session
                .fetch
                .sessions
                .lock()
                .unwrap()
                .values()
                .filter_map(Weak::upgrade)
                .any(|other| {
                    other.id != session.id
                        && !other.cancelled.load(Ordering::Acquire)
                        && !other.reported.load(Ordering::Acquire)
                });
            if !another {
                let failure = if let NativeResult::Failed(error) = result {
                    Some(error)
                } else {
                    None
                };
                cancel_job(core.clone(), job.clone(), true).await?;
                if let Some(error) = failure {
                    core.phase(
                        &job,
                        Phase::Failed,
                        Some(error.chars().take(2048).collect()),
                    );
                    save(core, job).await?;
                }
            }
        }
        NativeResult::MoveCommitted { consumer, entries } => {
            {
                let mut r = job.record.lock().unwrap();
                ensure!(
                    r.operation == Operation::Move && r.manifest.is_some(),
                    "The Move files have not been verified"
                );
                let entries = entries
                    .into_iter()
                    .map(u32::try_from)
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                let receipt = if let Some(existing) = &r.native_move {
                    ensure!(
                        existing.consumer == consumer && existing.entries == entries,
                        "Another native consumer already owns this Move"
                    );
                    existing.clone()
                } else {
                    MoveReceipt {
                        paste: new_id()?,
                        consumer,
                        entries,
                    }
                };
                r.native_move = Some(receipt);
                if let Some(paste) = &mut r.view.paste {
                    paste.stage = PasteStage::RemovingOriginals;
                }
                r.view.phase = Phase::Verifying;
            }
            core.wake();
            save(core.clone(), job.clone()).await?;
            retry_move(core, job);
        }
    }
    Ok(())
}

pub(in crate::group::file_transfer) fn retry_move(core: Arc<Core>, job: Arc<Job>) {
    if job.control_running.swap(true, Ordering::AcqRel) {
        return;
    }
    tokio::spawn(async move {
        let receipt = job.record.lock().unwrap().native_move.clone();
        if let Some(receipt) = receipt
            && let Err(error) = finish_remote_move(core.clone(), job.clone(), receipt).await
        {
            {
                let mut r = job.record.lock().unwrap();
                if r.move_outcome.is_none() {
                    r.view.phase = Phase::Paused;
                    r.view.pause_reason = Some(PauseReason::Connection);
                    r.view.error = Some(format!(
                        "Move confirmation will resume when the source reconnects: {error:#}"
                    ));
                    if let Some(paste) = &mut r.view.paste {
                        paste.stage = PasteStage::RemovingOriginals;
                    }
                }
            }
            core.wake();
            let _ = save(core.clone(), job.clone()).await;
        }
        *job.retry.lock().unwrap() = Instant::now() + RETRY;
        job.control_running.store(false, Ordering::Release);
    });
}

pub(in crate::group::file_transfer) async fn finish_remote_move(
    core: Arc<Core>,
    job: Arc<Job>,
    receipt: MoveReceipt,
) -> Result<()> {
    let record = job.record.lock().unwrap().clone();
    if record.move_outcome.is_some() {
        return Ok(());
    }
    let mut pipe = pipe(&core, &record.view.peer, &record.workspace).await?;
    pipe.send(&Packet::NativeMoveCommitted {
        offer: record
            .offer
            .context("The native Move offer is unavailable")?,
        id: record.export,
        manifest: record
            .manifest
            .context("The native Move manifest is unavailable")?
            .digest()?,
        paste: receipt.paste,
        consumer: receipt.consumer,
        entries: receipt.entries,
    })
    .await?;
    let outcome = loop {
        match pipe.receive().await? {
            Packet::Working => continue,
            Packet::MoveFinalized { outcome } => break outcome,
            Packet::Error(error) => anyhow::bail!("{error}"),
            _ => anyhow::bail!("The source could not confirm the Move"),
        }
    };
    {
        let mut r = job.record.lock().unwrap();
        r.move_outcome = Some(outcome);
        r.view.phase = Phase::Completed;
        r.view.pause_reason = None;
        if let Some(paste) = &mut r.view.paste {
            paste.stage = match outcome {
                protocol::MoveOutcome::Moved => PasteStage::Moved,
                protocol::MoveOutcome::OriginalsRetained | protocol::MoveOutcome::NeedsRecovery => {
                    PasteStage::OriginalsRetained
                }
            };
        }
        r.view.error = (outcome != protocol::MoveOutcome::Moved).then(|| {
            if outcome == protocol::MoveOutcome::NeedsRecovery {
                "The files were copied. The Move needs attention on the source computer."
            } else {
                "The files were copied; the originals were kept on the source computer."
            }
            .into()
        });
    }
    core.wake();
    save(core, job).await
}
