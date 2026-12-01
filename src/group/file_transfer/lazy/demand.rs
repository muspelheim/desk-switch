//! Registers demand for a local offer and prepares its files for delivery.

use super::super::connection::retryable;
use super::super::control::reject_cancelled_registration;
use super::super::jobs::save;
use super::super::outgoing::send_job;
use super::super::protocol::{Operation, Origin, Packet};
use super::super::{
    Core, Direction, Job, PasteStage, PasteView, Phase, Record, Running, Transfer, job_id, millis,
    protocol, transport,
};
use super::fetch::set_user_pause;
use super::leases::local_lease;
use super::{LocalOffer, MoveGrant, pipe};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

async fn grant_move(
    core: Arc<Core>,
    offer: Arc<LocalOffer>,
    peer: &str,
    wire: &str,
) -> Result<Option<MoveGrant>> {
    if offer.operation != Operation::Move || !offer.active.load(Ordering::Acquire) {
        return Ok(None);
    }
    let workspace = core.trust.lock().unwrap().workspace_id.clone();
    if !core.allowed(&workspace, peer, Origin::Clipboard) {
        return Ok(None);
    }
    let paths = offer.paths.clone();
    let sequence = offer.sequence;
    // This bounded worker reads native formats only; it never opens file data.
    // A late OPEN lease cannot renew an original Cut after another local Copy.
    let _slot = core.prepare.clone().acquire_owned().await?;
    let current = tokio::task::spawn_blocking(move || {
        crate::group::clipboard_files::read().map(|selection| {
            selection.is_some_and(|selection| {
                selection.sequence == sequence
                    && selection.paths == paths
                    && selection.operation == Operation::Move
            })
        })
    })
    .await?
    .unwrap_or(false);
    if !current
        || !offer.active.load(Ordering::Acquire)
        || !core.allowed(&workspace, peer, Origin::Clipboard)
    {
        return Ok(None);
    }
    let mut claim = offer.move_claim.lock().unwrap();
    if claim
        .as_ref()
        .is_some_and(|(owner, id)| owner != peer || id != wire)
    {
        return Ok(None);
    }
    let grant = MoveGrant {
        cut_grant: offer
            .cut_grant
            .clone()
            .context("The source selection was not cut")?,
        cut_roots: offer
            .selection
            .lock()
            .unwrap()
            .as_ref()
            .context("The source Cut has already been finalized")?
            .cut_root_digest()?,
    };
    *claim = Some((peer.to_owned(), wire.to_owned()));
    Ok(Some(grant))
}

pub(in crate::group::file_transfer) async fn demand(
    core: Arc<Core>,
    peer: String,
    offer_id: String,
    wire: String,
    operation: Operation,
    lease: String,
    pipe: &mut transport::Connection,
) -> Result<()> {
    protocol::valid_id(&wire)?;
    protocol::valid_id(&offer_id)?;
    protocol::valid_id(&lease)?;
    let id = job_id(&wire, &peer);
    let existing = core.jobs.lock().unwrap().get(&id).cloned();
    if let Some(job) = existing {
        let record = job.record.lock().unwrap().clone();
        ensure!(
            core.allowed(&record.workspace, &peer, Origin::Send)
                && record.offer.as_ref() == Some(&offer_id)
                && record.operation == operation
                && record.view.direction == Direction::Sending,
            "The pasted file identity was reused"
        );
        if record.view.phase == Phase::Cancelled {
            pipe.send(&Packet::Cancel).await?;
            return Ok(());
        }
        set_user_pause(&core, &job, false);
        if record.manifest.is_some() {
            pipe.send(&Packet::Queued).await?;
            if !job.running.swap(true, Ordering::AcqRel) {
                let c = core.clone();
                tokio::spawn(async move {
                    send_job(c, job).await;
                });
            }
        } else {
            let offer = core
                .lazy
                .lock()
                .unwrap()
                .locals
                .get(&offer_id)
                .cloned()
                .context("The source preparation cannot resume. Copy the files again.")?;
            pipe.send(&Packet::Queued).await?;
            if !job.running.swap(true, Ordering::AcqRel) {
                tokio::spawn(async move {
                    prepare_demand(core, job, offer).await;
                });
            }
        }
        return Ok(());
    }
    local_lease(&core, &peer, &offer_id, &lease, false)?;
    let offer = core
        .lazy
        .lock()
        .unwrap()
        .locals
        .get(&offer_id)
        .cloned()
        .context("These copied files are no longer available. Copy them again.")?;
    ensure!(
        offer.operation == operation,
        "The copied file operation changed"
    );
    let move_grant = if operation == Operation::Move {
        grant_move(core.clone(), offer.clone(), &peer, &wire).await?
    } else {
        None
    };
    let trust = core.trust.lock().unwrap().clone();
    ensure!(
        core.allowed(&trust.workspace_id, &peer, Origin::Clipboard),
        "Shared file clipboard is disabled"
    );
    let job = core.insert(Record {
        workspace: trust.workspace_id,
        export: wire,
        stamp: Some(offer.stamp.clone()),
        created: millis(),
        manifest: None,
        cancel_notified: false,
        user_paused: false,
        peer_paused: false,
        offer: Some(offer_id),
        operation,
        native_move: None,
        move_binding: None,
        move_outcome: None,
        move_grant,
        view: Transfer {
            id,
            peer,
            direction: Direction::Sending,
            origin: Origin::Clipboard,
            name: offer.description.name.clone(),
            phase: Phase::Preparing,
            bytes: 0,
            total: offer.description.total,
            files: offer.description.entries.len() as u32,
            error: None,
            paths: vec![],
            clipboard_ready: false,
            clipboard_pending: false,
            clipboard_skipped: false,
            paste: Some(PasteView {
                operation,
                stage: PasteStage::Preparing,
                destination: None,
                reports_completion: operation == Operation::Move,
            }),
            pause_reason: None,
            current_name: None,
            recovery_paths: vec![],
        },
    })?;
    if reject_cancelled_registration(core.clone(), job.clone()).await? {
        pipe.send(&Packet::Cancel).await?;
        return Ok(());
    }
    save(core.clone(), job.clone()).await?;
    pipe.send(&Packet::Queued).await?;
    job.running.store(true, Ordering::Release);
    tokio::spawn(async move {
        prepare_demand(core, job, offer).await;
    });
    Ok(())
}

pub(super) async fn prepare_demand(core: Arc<Core>, job: Arc<Job>, offer: Arc<LocalOffer>) {
    let result = async {
        let _running = Running(job.clone());
        let _prepare = core.prepare.clone().acquire_owned().await?;
        core.check(&job)?;
        let used = {
            let jobs = core.jobs.lock().unwrap();
            let mut seen = BTreeSet::new();
            jobs.values()
                .filter_map(|candidate| {
                    let r = candidate.record.lock().unwrap();
                    (r.view.direction == Direction::Sending
                        && r.manifest.is_some()
                        && !matches!(r.view.phase, Phase::Completed | Phase::Cancelled)
                        && seen.insert(r.export.clone()))
                    .then_some(r.view.total)
                })
                .sum::<u64>()
        };
        let budget = protocol::MAX_TOTAL.saturating_sub(used);
        let c = core.clone();
        let j = job.clone();
        let source = offer.clone();
        let export_id = job.record.lock().unwrap().export.clone();
        let export = tokio::task::spawn_blocking(move || {
            let selected = source.selection.lock().unwrap();
            let selected = selected
                .as_ref()
                .context("The cut selection has already been finalized")?;
            let cancel = AtomicBool::new(false);
            selected.prepare(&c.dir, &export_id, budget, &cancel, |bytes| {
                let mut paused = j.paused.lock().unwrap();
                while *paused
                    && !j.cancel.load(Ordering::Acquire)
                    && !c.stopping.load(Ordering::Acquire)
                {
                    paused = j.pause_changed.wait(paused).unwrap();
                }
                cancel.store(
                    j.cancel.load(Ordering::Acquire) || c.stopping.load(Ordering::Acquire),
                    Ordering::Release,
                );
                c.progress(&j, bytes);
            })
        })
        .await??;
        ensure!(
            export.manifest.description() == offer.description,
            "The copied files changed. Copy them again before pasting."
        );
        {
            let mut record = job.record.lock().unwrap();
            record.manifest = Some(export.manifest.clone());
            record.view.total = export.manifest.total;
            record.view.files = export.manifest.entries.len() as u32;
        }
        core.progress(&job, 0);
        core.phase(&job, Phase::Connecting, None);
        save(core.clone(), job.clone()).await?;
        Ok::<_, anyhow::Error>(())
    }
    .await;
    if let Err(error) = result {
        let phase = if job.cancel.load(Ordering::Acquire) {
            Phase::Cancelled
        } else if retryable(&error) {
            Phase::Paused
        } else {
            Phase::Failed
        };
        core.phase(&job, phase, Some(format!("{error:#}")));
        let _ = save(core.clone(), job.clone()).await;
        let peer = job.record.lock().unwrap().view.peer.clone();
        let workspace = job.record.lock().unwrap().workspace.clone();
        if let Ok(mut pipe) = pipe(&core, &peer, &workspace).await {
            let id = job.record.lock().unwrap().export.clone();
            let _ = pipe
                .send(&Packet::PasteFailed {
                    id,
                    error: format!("{error:#}"),
                    retryable: retryable(&error),
                })
                .await;
        }
    }
}
