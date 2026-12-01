//! Finalizes source-side Move operations from confirmed native results.

use super::super::jobs::save;
use super::super::protocol::{Operation, Origin, Packet};
use super::super::{Core, Direction, PasteStage, Phase, job_id, protocol, storage, transport};
use super::MoveReceipt;
use super::offers::retire_consumed;
use crate::group::clipboard_files::provider::NativeConsumer;
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

pub(in crate::group::file_transfer) struct SourceMoveRequest {
    pub(in crate::group::file_transfer) offer: String,
    pub(in crate::group::file_transfer) id: String,
    pub(in crate::group::file_transfer) digest: String,
    pub(in crate::group::file_transfer) paste: String,
    pub(in crate::group::file_transfer) consumer: NativeConsumer,
    pub(in crate::group::file_transfer) entries: Vec<u32>,
}

pub(in crate::group::file_transfer) async fn source_move(
    core: Arc<Core>,
    peer: String,
    request: SourceMoveRequest,
    pipe: &mut transport::Connection,
) -> Result<()> {
    let SourceMoveRequest {
        offer: offer_id,
        id,
        digest,
        paste,
        consumer,
        entries,
    } = request;
    protocol::valid_id(&id)?;
    protocol::valid_id(&paste)?;
    consumer.validate()?;
    let job = core
        .jobs
        .lock()
        .unwrap()
        .get(&job_id(&id, &peer))
        .cloned()
        .context("The source Move transfer is unavailable")?;
    let mut heartbeat = tokio::time::interval_at(
        tokio::time::Instant::now() + Duration::from_secs(2),
        Duration::from_secs(2),
    );
    // Validate the latest record only after acquiring the per-job finalizer.
    // A duplicate receipt waits for the first durable outcome, never races a
    // recovery read against the first journal creation.
    let _finalizer = loop {
        tokio::select! {
            guard = job.move_finalizer.lock() => break guard,
            _ = heartbeat.tick() => { pipe.send(&Packet::Working).await?; }
        }
    };
    let record = job.record.lock().unwrap().clone();
    ensure!(
        core.allowed(&record.workspace, &peer, Origin::Send)
            && record.view.direction == Direction::Sending
            && record.operation == Operation::Move
            && record.offer.as_ref() == Some(&offer_id),
        "This transfer has no source Cut authority"
    );
    let manifest = record
        .manifest
        .context("The source files have not been prepared")?;
    ensure!(
        manifest.digest()? == digest,
        "The native Move receipt names different files"
    );
    let indices = entries.iter().copied().collect::<BTreeSet<_>>();
    ensure!(
        indices.len() == entries.len() && indices.into_iter().eq(0..manifest.entries.len() as u32),
        "A native Move must confirm every selected file and folder"
    );
    let receipt = MoveReceipt {
        paste: paste.clone(),
        consumer,
        entries,
    };
    if let Some(existing) = &record.native_move {
        ensure!(
            existing.paste == receipt.paste
                && existing.consumer == receipt.consumer
                && existing.entries == receipt.entries,
            "A different native Move already claimed these files"
        );
    }
    if let Some(outcome) = record.move_outcome {
        pipe.send(&Packet::MoveFinalized { outcome }).await?;
        return Ok(());
    }
    // A lease or an old Cut URI cannot acquire source deletion authority after
    // retirement. Such a paste remains a successful Copy with originals kept.
    let Some(grant) = record
        .move_grant
        .filter(|_| !job.cancel.load(Ordering::Acquire))
    else {
        {
            let mut r = job.record.lock().unwrap();
            r.native_move = Some(receipt);
            r.move_outcome = Some(protocol::MoveOutcome::OriginalsRetained);
            r.view.phase = Phase::Completed;
            r.view.error = Some("The files were copied; the original Cut was no longer current, so its originals were kept.".into());
            if let Some(paste) = &mut r.view.paste {
                paste.stage = PasteStage::OriginalsRetained;
            }
        }
        save(core.clone(), job.clone()).await?;
        core.wake();
        pipe.send(&Packet::MoveFinalized {
            outcome: protocol::MoveOutcome::OriginalsRetained,
        })
        .await?;
        return Ok(());
    };
    let source = core.lazy.lock().unwrap().locals.get(&offer_id).cloned();
    let binding = if let Some(binding) = record.move_binding {
        ensure!(
            binding.paste == paste && binding.manifest_digest == digest,
            "The source Move binding changed"
        );
        binding
    } else {
        storage::source_move::SourceMoveBinding {
            workspace: record.workspace.clone(),
            peer: peer.clone(),
            offer: offer_id.clone(),
            paste,
            export: id,
            manifest_digest: digest,
            cut_grant: grant.cut_grant,
            cut_roots: grant.cut_roots,
        }
    };
    {
        let mut r = job.record.lock().unwrap();
        r.native_move = Some(receipt);
        r.move_binding = Some(binding.clone());
        r.view.phase = Phase::Verifying;
        if let Some(paste) = &mut r.view.paste {
            paste.stage = PasteStage::RemovingOriginals;
        }
    }
    save(core.clone(), job.clone()).await?;
    core.wake();
    let dir = core.dir.clone();
    let saved_binding = binding.clone();
    let progress_core = core.clone();
    let progress_job = job.clone();
    let mut task = tokio::task::spawn_blocking(move || {
        if let Some(source) = &source {
            source.active.store(false, Ordering::Release);
            let selected = source.selection.lock().unwrap().take();
            if let Some(selected) = selected {
                return selected.finalize_move_with_progress(
                    &dir,
                    &manifest,
                    &saved_binding,
                    |_, _, name| {
                        progress_job.record.lock().unwrap().view.current_name =
                            Some(name.to_owned());
                        progress_core.wake();
                    },
                );
            }
        }
        storage::source_move::recover_source_move(&dir, &saved_binding)
    });
    let result = loop {
        tokio::select! {
            result = &mut task => break result?,
            _ = heartbeat.tick() => { let _ = pipe.send(&Packet::Working).await; }
        }
    };
    let (outcome, locations, error) = match result {
        Ok(result) => (
            match result.state {
                storage::source_move::SourceMoveState::Moved => protocol::MoveOutcome::Moved,
                storage::source_move::SourceMoveState::OriginalsRetained => {
                    protocol::MoveOutcome::OriginalsRetained
                }
                storage::source_move::SourceMoveState::NeedsRecovery => {
                    protocol::MoveOutcome::NeedsRecovery
                }
            },
            result.locations,
            None,
        ),
        // A missing journal means the sender restarted before any source was
        // detached. Terminalize as Copy-with-originals-kept instead of retrying
        // the same impossible cleanup forever.
        Err(error)
            if error
                .downcast_ref::<storage::source_move::NoSourceMoveJournal>()
                .is_some() =>
        {
            (
                protocol::MoveOutcome::OriginalsRetained,
                vec![],
                Some(
                    "The files were copied; the source cleanup record was unavailable, so originals were kept."
                        .into(),
                ),
            )
        }
        // An I/O error can occur after detach. It does not prove that originals
        // are still at their old names; retain the journal for source recovery.
        Err(error) => (
            protocol::MoveOutcome::NeedsRecovery,
            vec![],
            Some(format!("{error:#}")),
        ),
    };
    {
        let mut r = job.record.lock().unwrap();
        r.move_outcome = Some(outcome);
        r.view.phase = Phase::Completed;
        r.view.error = error;
        r.view.current_name = None;
        r.view.recovery_paths = locations
            .iter()
            .filter_map(|location| location.recovery.clone())
            .collect();
        if let Some(paste) = &mut r.view.paste {
            paste.stage = match outcome {
                protocol::MoveOutcome::Moved => PasteStage::Moved,
                _ => PasteStage::OriginalsRetained,
            };
        }
    }
    save(core.clone(), job.clone()).await?;
    core.wake();
    retire_consumed(&core, &offer_id, outcome == protocol::MoveOutcome::Moved);
    pipe.send(&Packet::MoveFinalized { outcome }).await?;
    Ok(())
}
