//! Dispatches authenticated peer requests and registers incoming transfers.

use super::connection::{RetryLater, retryable};
use super::control::{cancel_job, reject_cancelled_registration};
use super::jobs::{reserve_incoming, save};
use super::protocol::{Kind, Operation, Origin, Packet};
use super::receive::receive_inner;
use super::{
    Core, Direction, Phase, Record, Running, Transfer, job_id, lazy, millis, protocol, storage,
    transport,
};
use anyhow::{Context, Result, ensure};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;
use tokio::net::TcpStream;

pub(super) async fn incoming_connection(core: Arc<Core>, stream: TcpStream) -> Result<()> {
    let trust = core.trust.lock().unwrap().clone();
    ensure!(
        !trust.workspace_id.is_empty(),
        "The workspace membership is not ready"
    );
    let peers = trust.peers.keys().cloned().collect();
    let (peer, mut pipe) =
        transport::accept(stream, &core.identity, &trust.workspace_id, &peers).await?;
    let first = pipe.receive().await?;
    match first {
        Packet::ClipboardOffer {
            id,
            description,
            stamp,
            operation,
        } => lazy::incoming_offer(core, peer, id, description, stamp, operation, &mut pipe).await,
        Packet::RetireOffer { id } => {
            protocol::valid_id(&id)?;
            lazy::retired_remote(&core, &peer, &id);
            pipe.send(&Packet::Queued).await
        }
        Packet::LeaseOffer { offer, lease } => {
            lazy::local_lease(&core, &peer, &offer, &lease, false)?;
            pipe.send(&Packet::Queued).await
        }
        Packet::ReleaseOfferLease { offer, lease } => {
            lazy::local_lease(&core, &peer, &offer, &lease, true)?;
            pipe.send(&Packet::Queued).await
        }
        Packet::PasteDemand {
            offer,
            id,
            operation,
            lease,
        } => {
            if let Err(error) =
                lazy::demand(core, peer, offer, id, operation, lease, &mut pipe).await
            {
                pipe.send(&Packet::Error(
                    format!("{error:#}").chars().take(2048).collect(),
                ))
                .await?;
            }
            Ok(())
        }
        Packet::PauseTransfer { id } => {
            protocol::valid_id(&id)?;
            let job = core.jobs.lock().unwrap().get(&job_id(&id, &peer)).cloned();
            if let Some(job) = job {
                lazy::set_peer_pause(&core, &job, true);
                core.phase(&job, Phase::Paused, None);
                save(core.clone(), job).await?;
            }
            pipe.send(&Packet::Queued).await
        }
        Packet::PasteFailed {
            id,
            error,
            retryable,
        } => {
            protocol::valid_id(&id)?;
            let job = core.jobs.lock().unwrap().get(&job_id(&id, &peer)).cloned();
            if let Some(job) = job {
                ensure!(
                    job.record.lock().unwrap().view.direction == Direction::Receiving,
                    "Only the sender can report preparation failure"
                );
                core.phase(
                    &job,
                    if retryable {
                        Phase::Paused
                    } else {
                        Phase::Failed
                    },
                    Some(error.chars().take(2048).collect()),
                );
                save(core.clone(), job).await?;
            }
            pipe.send(&Packet::Queued).await
        }
        Packet::NativeMoveCommitted {
            offer,
            id,
            manifest,
            paste,
            consumer,
            entries,
        } => {
            if let Err(error) = lazy::source_move(
                core,
                peer,
                lazy::SourceMoveRequest {
                    offer,
                    id,
                    digest: manifest,
                    paste,
                    consumer,
                    entries,
                },
                &mut pipe,
            )
            .await
            {
                pipe.send(&Packet::Error(
                    format!("{error:#}").chars().take(2048).collect(),
                ))
                .await?;
            }
            Ok(())
        }
        Packet::Announce { .. } => {
            // Wire v2 accepts metadata offers only. A v1-style announcement
            // cannot create transfer intent, reserve a clipboard or read files.
            pipe.send(&Packet::Error(
                "Update Desk Switch on both computers to paste shared files".into(),
            ))
            .await
        }
        control_packet @ (Packet::Resume { .. } | Packet::CancelTransfer { .. }) => {
            let (id, cancel) = match control_packet {
                Packet::Resume { id } => (id, false),
                Packet::CancelTransfer { id } => (id, true),
                _ => unreachable!(),
            };
            protocol::valid_id(&id)?;
            ensure!(
                core.allowed(&trust.workspace_id, &peer, Origin::Send),
                "The computer is no longer authorized for this file transfer"
            );
            if cancel {
                let c = core.clone();
                let workspace = trust.workspace_id.clone();
                let source = peer.clone();
                let export = id.clone();
                tokio::task::spawn_blocking(move || {
                    storage::remember_cancel(&c.dir, &workspace, &source, &export)
                })
                .await??;
                let job = core.jobs.lock().unwrap().get(&job_id(&id, &peer)).cloned();
                if let Some(job) = job {
                    job.record.lock().unwrap().cancel_notified = true;
                    let _ = cancel_job(core.clone(), job, false).await;
                }
                pipe.send(&Packet::Queued).await?;
                return Ok(());
            }
            let job = core
                .jobs
                .lock()
                .unwrap()
                .get(&job_id(&id, &peer))
                .cloned()
                .context("The requested file export is unavailable")?;
            {
                let r = job.record.lock().unwrap();
                ensure!(
                    r.workspace == trust.workspace_id && r.view.peer == peer,
                    "The file transfer belongs to another workspace"
                );
                ensure!(
                    core.allowed(
                        &r.workspace,
                        &r.view.peer,
                        if r.offer.is_some() || cancel {
                            Origin::Send
                        } else {
                            r.view.origin
                        }
                    ),
                    "The computer is no longer authorized for this file transfer"
                );
            }
            let native = {
                let r = job.record.lock().unwrap();
                ensure!(
                    (r.view.direction == Direction::Sending || r.offer.is_some())
                        && (r.manifest.is_some() || r.offer.is_some())
                        && !matches!(r.view.phase, Phase::Cancelled | Phase::Completed),
                    "The requested file export cannot be resumed"
                );
                r.offer.is_some()
            };
            if native {
                lazy::set_user_pause(&core, &job, false);
                lazy::resume_after_peer(core.clone(), job.clone());
            } else {
                job.cancel.store(false, Ordering::Release);
                *job.retry.lock().unwrap() = Instant::now();
                core.phase(&job, Phase::Paused, None);
            }
            pipe.send(&Packet::Queued).await?;
            Ok(())
        }
        Packet::Offer {
            manifest,
            origin,
            stamp,
        } => {
            manifest.validate()?;
            let id = job_id(&manifest.id, &peer);
            let existing = core.jobs.lock().unwrap().get(&id).cloned();
            let native_demand = existing.as_ref().is_some_and(|job| {
                let r = job.record.lock().unwrap();
                r.offer.is_some()
                    && r.view.paste.is_some()
                    && r.view.direction == Direction::Receiving
            });
            ensure!(
                core.allowed(
                    &trust.workspace_id,
                    &peer,
                    if native_demand { Origin::Send } else { origin }
                ),
                "Shared file clipboard is disabled or this computer is no longer trusted"
            );
            ensure!(
                origin != Origin::Clipboard || existing.is_some(),
                "Paste the copied files before receiving their contents"
            );
            ensure!(
                (origin == Origin::Clipboard) == stamp.is_some(),
                "Invalid file clipboard offer"
            );
            if let Some(stamp) = &stamp {
                ensure!(
                    stamp.author == peer && stamp.counter > 0,
                    "Invalid file clipboard author"
                );
            }
            let c = core.clone();
            let workspace = trust.workspace_id.clone();
            let source = peer.clone();
            let export = manifest.id.clone();
            if tokio::task::spawn_blocking(move || {
                storage::was_cancelled(&c.dir, &workspace, &source, &export)
            })
            .await??
            {
                pipe.send(&Packet::Cancel).await?;
                return Ok(());
            }
            let _reservation = match reserve_incoming(&core, &id, manifest.total) {
                Ok(reservation) => reservation,
                Err(error) => {
                    let reply = if error.downcast_ref::<RetryLater>().is_some() {
                        Packet::Busy
                    } else {
                        Packet::Error(crate::workspace::management::status_text(
                            error.to_string(),
                            512,
                        ))
                    };
                    pipe.send(&reply).await?;
                    return Ok(());
                }
            };
            let job = if let Some(job) = existing {
                lazy::expected_manifest(&core, &job, &manifest)?;
                let phase = {
                    let mut r = job.record.lock().unwrap();
                    ensure!(
                        r.workspace == trust.workspace_id
                            && r.view.direction == Direction::Receiving
                            && (r.manifest.as_ref() == Some(&manifest)
                                || (r.manifest.is_none() && origin == Origin::Clipboard))
                            && r.view.origin == origin
                            && r.stamp == stamp,
                        "This transfer identity was reused with different files"
                    );
                    r.manifest = Some(manifest.clone());
                    r.view.name = manifest.name.clone();
                    r.view.total = manifest.total;
                    r.view.files = manifest
                        .entries
                        .iter()
                        .filter(|e| matches!(e.kind, Kind::File { .. }))
                        .count() as u32;
                    r.view.phase
                };
                if phase == Phase::Completed {
                    pipe.send(&Packet::Complete).await?;
                    return Ok(());
                }
                if phase == Phase::Cancelled {
                    pipe.send(&Packet::Cancel).await?;
                    job.record.lock().unwrap().cancel_notified = true;
                    save(core.clone(), job.clone()).await?;
                    return Ok(());
                }
                job
            } else {
                core.insert(Record {
                    workspace: trust.workspace_id.clone(),
                    export: manifest.id.clone(),
                    stamp: stamp.clone(),
                    created: millis(),
                    manifest: Some(manifest.clone()),
                    cancel_notified: false,
                    user_paused: false,
                    peer_paused: false,
                    offer: None,
                    operation: Operation::Copy,
                    native_move: None,
                    move_binding: None,
                    move_outcome: None,
                    move_grant: None,
                    view: Transfer {
                        id: id.clone(),
                        peer: peer.clone(),
                        direction: Direction::Receiving,
                        origin,
                        name: manifest.name.clone(),
                        phase: Phase::Connecting,
                        bytes: 0,
                        total: manifest.total,
                        files: manifest
                            .entries
                            .iter()
                            .filter(|e| matches!(e.kind, Kind::File { .. }))
                            .count() as u32,
                        error: None,
                        paths: vec![],
                        clipboard_ready: false,
                        clipboard_pending: false,
                        clipboard_skipped: origin == Origin::Clipboard,
                        paste: None,
                        pause_reason: None,
                        current_name: None,
                        recovery_paths: vec![],
                    },
                })?
            };
            if reject_cancelled_registration(core.clone(), job.clone()).await? {
                pipe.send(&Packet::Cancel).await?;
                return Ok(());
            }
            ensure!(
                !job.running.swap(true, Ordering::AcqRel),
                "This file transfer is already active"
            );
            let _running = Running(job.clone());
            let Ok(_slot) = core.slots.clone().try_acquire_owned() else {
                core.phase(
                    &job,
                    Phase::Paused,
                    Some("Waiting for another file transfer to finish".into()),
                );
                pipe.send(&Packet::Busy).await?;
                return Ok(());
            };
            let result = async {
                save(core.clone(), job.clone()).await?;
                receive_inner(core.clone(), job.clone(), &mut pipe, manifest).await
            }
            .await;
            if let Err(error) = &result {
                if job.record.lock().unwrap().view.phase == Phase::Completed {
                    return result;
                }
                let cancelled = job.cancel.load(Ordering::Acquire);
                let phase = if cancelled {
                    Phase::Cancelled
                } else if retryable(error) {
                    Phase::Paused
                } else {
                    Phase::Failed
                };
                core.phase(&job, phase, Some(format!("{error:#}")));
                let reply = if cancelled {
                    Packet::Cancel
                } else {
                    Packet::Error(crate::workspace::management::status_text(
                        format!("{error:#}"),
                        512,
                    ))
                };
                let acknowledged = pipe.send(&reply).await.is_ok();
                if cancelled && acknowledged {
                    job.record.lock().unwrap().cancel_notified = true;
                }
                if cancelled {
                    let _ = cancel_job(core.clone(), job.clone(), false).await;
                }
                let _ = save(core.clone(), job).await;
            }
            result
        }
        _ => anyhow::bail!("The file transfer did not begin with an authorized export"),
    }
}
