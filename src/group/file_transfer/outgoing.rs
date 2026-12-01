//! Prepares exports and sends file manifests and verified chunks.

use super::connection::{receive_packet, retryable, work};
use super::control::{cancel_job, queue_control};
use super::jobs::save;
use super::protocol::{CHUNK, Kind, Operation, Origin, Packet};
use super::{
    CHUNKS_IN_FLIGHT, Core, Direction, FileEvent, Job, PasteStage, Phase, RETRY, Record, Running,
    Transfer, job_id, millis, protocol, storage, transport,
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

pub(super) async fn prepare(
    core: Arc<Core>,
    id: String,
    targets: Vec<String>,
    paths: Vec<PathBuf>,
    origin: Origin,
) -> Result<()> {
    let result = prepare_inner(core.clone(), id.clone(), targets, paths, origin).await;
    if let Err(error) = &result {
        let jobs = core
            .jobs
            .lock()
            .unwrap()
            .values()
            .filter(|job| job.record.lock().unwrap().export == id)
            .cloned()
            .collect::<Vec<_>>();
        for job in jobs {
            if !job.record.lock().unwrap().view.phase.terminal() {
                if origin == Origin::Send {
                    job.record.lock().unwrap().cancel_notified = true;
                }
                core.phase(&job, Phase::Failed, Some(format!("{error:#}")));
                let _ = save(core.clone(), job.clone()).await;
                if origin == Origin::Clipboard {
                    queue_control(core.clone(), job, true);
                }
            }
        }
    }
    result
}
async fn prepare_inner(
    core: Arc<Core>,
    id: String,
    targets: Vec<String>,
    paths: Vec<PathBuf>,
    origin: Origin,
) -> Result<()> {
    let trust = core.trust.lock().unwrap().clone();
    let stamp = (origin == Origin::Clipboard).then(|| core.stamp(&trust.own));
    let mut jobs = Vec::new();
    for target in targets {
        if !core.allowed(&trust.workspace_id, &target, origin) {
            continue;
        }
        let record = Record {
            workspace: trust.workspace_id.clone(),
            export: id.clone(),
            stamp: stamp.clone(),
            created: millis(),
            manifest: None,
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
                id: job_id(&id, &target),
                peer: target,
                direction: Direction::Sending,
                origin,
                name: paths
                    .first()
                    .and_then(|p| p.file_name())
                    .map(|v| v.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Files and folders".into()),
                phase: Phase::Preparing,
                bytes: 0,
                total: 0,
                files: 0,
                error: None,
                paths: vec![],
                clipboard_ready: false,
                clipboard_pending: false,
                clipboard_skipped: false,
                paste: None,
                pause_reason: None,
                current_name: None,
                recovery_paths: vec![],
            },
        };
        if let Ok(job) = core.insert(record) {
            if origin == Origin::Send {
                let id = job.record.lock().unwrap().view.id.clone();
                core.events
                    .lock()
                    .unwrap()
                    .push_back(FileEvent::SendStarted { id });
                core.wake();
            }
            jobs.push(job);
        }
    }
    if jobs.is_empty() {
        return Ok(());
    }
    let _preparing = jobs
        .iter()
        .map(|job| {
            job.running.store(true, Ordering::Release);
            Running(job.clone())
        })
        .collect::<Vec<_>>();
    for job in &jobs {
        save(core.clone(), job.clone()).await?;
    }
    if origin == Origin::Clipboard {
        let mut announcing = tokio::task::JoinSet::new();
        for job in &jobs {
            let peer = job.record.lock().unwrap().view.peer.clone();
            if trust.peers.get(&peer).is_some_and(|peer| peer.online) {
                let c = core.clone();
                let j = job.clone();
                announcing.spawn(async move {
                    let _ = announce(c, j).await;
                });
            }
        }
        while announcing.join_next().await.is_some() {}
    }
    let _prepare = core.prepare.clone().acquire_owned().await?;
    let used = {
        let all = core.jobs.lock().unwrap();
        let mut seen = BTreeSet::new();
        all.values()
            .filter_map(|job| {
                let r = job.record.lock().unwrap();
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
    let preparation_jobs = jobs.clone();
    let export_id = id.clone();
    let result = tokio::task::spawn_blocking(move || {
        let cancel = AtomicBool::new(
            preparation_jobs
                .iter()
                .all(|job| job.cancel.load(Ordering::Acquire)),
        );
        storage::Export::prepare_with_limit(&c.dir, &export_id, &paths, budget, &cancel, |bytes| {
            cancel.store(
                preparation_jobs
                    .iter()
                    .all(|job| job.cancel.load(Ordering::Acquire))
                    || c.stopping.load(Ordering::Acquire),
                Ordering::Release,
            );
            for job in &preparation_jobs {
                c.progress(job, bytes);
            }
        })
    })
    .await?;
    match result {
        Ok(export) => {
            let manifest = export.manifest.clone();
            for job in jobs {
                if job.cancel.load(Ordering::Acquire) {
                    continue;
                }
                {
                    let mut r = job.record.lock().unwrap();
                    r.view.name = manifest.name.clone();
                    r.view.total = manifest.total;
                    r.view.files = manifest
                        .entries
                        .iter()
                        .filter(|e| matches!(e.kind, Kind::File { .. }))
                        .count() as u32;
                    r.view.bytes = 0;
                    r.manifest = Some(manifest.clone());
                }
                core.phase(&job, Phase::Paused, None);
                save(core.clone(), job).await?;
            }
        }
        Err(error) => {
            for job in jobs {
                if origin == Origin::Send {
                    job.record.lock().unwrap().cancel_notified = true;
                }
                let phase = if job.cancel.load(Ordering::Acquire) {
                    Phase::Cancelled
                } else {
                    Phase::Failed
                };
                core.phase(&job, phase, Some(format!("{error:#}")));
                let _ = save(core.clone(), job.clone()).await;
                if origin == Origin::Clipboard {
                    queue_control(core.clone(), job, true);
                }
            }
        }
    }
    Ok(())
}
async fn announce(core: Arc<Core>, job: Arc<Job>) -> Result<()> {
    let _slot = core.slots.clone().acquire_owned().await?;
    core.check(&job)?;
    let record = job.record.lock().unwrap().clone();
    let address = core.address(&record.view.peer)?;
    let mut pipe = transport::connect(
        address,
        &core.identity,
        &record.view.peer,
        &record.workspace,
    )
    .await?;
    pipe.send(&Packet::Announce {
        id: record.export,
        name: record.view.name,
        stamp: record.stamp.context("Invalid file clipboard author")?,
    })
    .await?;
    ensure!(
        matches!(pipe.receive().await?, Packet::Queued),
        "The other computer could not prepare its file clipboard"
    );
    Ok(())
}

pub(super) async fn send_job(core: Arc<Core>, job: Arc<Job>) {
    let _running = Running(job.clone());
    let Ok(_slot) = core.slots.clone().acquire_owned().await else {
        return;
    };
    let result = send_inner(core.clone(), job.clone()).await;
    if let Err(error) = result {
        if job.cancel.load(Ordering::Acquire) {
            let _ = cancel_job(core.clone(), job.clone(), false).await;
        } else {
            let phase = if retryable(&error) {
                Phase::Paused
            } else {
                Phase::Failed
            };
            core.phase(&job, phase, Some(format!("{error:#}")));
            *job.retry.lock().unwrap() = Instant::now() + RETRY;
            let _ = save(core.clone(), job.clone()).await;
        }
    }
}
async fn send_inner(core: Arc<Core>, job: Arc<Job>) -> Result<()> {
    core.check(&job)?;
    let r = job.record.lock().unwrap().clone();
    let address = core.address(&r.view.peer)?;
    core.phase(&job, Phase::Connecting, None);
    let c = core.clone();
    let id = r.export.clone();
    let export =
        Arc::new(tokio::task::spawn_blocking(move || storage::Export::load(&c.dir, &id)).await??);
    ensure!(
        r.manifest.as_ref() == Some(&export.manifest),
        "The saved source export no longer matches this transfer"
    );
    core.check(&job)?;
    let mut pipe = transport::connect(address, &core.identity, &r.view.peer, &r.workspace).await?;
    pipe.send(&Packet::Offer {
        manifest: export.manifest.clone(),
        origin: r.view.origin,
        stamp: r.stamp.clone(),
    })
    .await?;
    match receive_packet(&mut pipe, &core, &job).await? {
        Packet::Accepted => {}
        Packet::Complete => {
            sent(&core, &job);
            core.progress(&job, r.view.total);
            save(core.clone(), job.clone()).await?;
            return Ok(());
        }
        Packet::Cancel => {
            job.record.lock().unwrap().cancel_notified = true;
            job.cancel.store(true, Ordering::Release);
            anyhow::bail!("The file transfer was cancelled");
        }
        Packet::Error(error) => {
            anyhow::bail!("{}", crate::workspace::management::status_text(error, 512))
        }
        _ => anyhow::bail!("The receiver did not accept this file transfer"),
    }
    core.phase(&job, Phase::Transferring, None);
    let mut complete = 0_u64;
    for (index, entry) in export.manifest.entries.iter().enumerate() {
        let Kind::File { size, .. } = &entry.kind else {
            continue;
        };
        job.record.lock().unwrap().view.current_name = entry.path.last().cloned();
        let reply = receive_packet(&mut pipe, &core, &job).await?;
        let (mut offset, prefix) = match reply {
            Packet::Ready {
                index: i,
                offset,
                prefix,
            } if i == index as u32 && offset <= *size && protocol::valid_hash(&prefix) => {
                (offset, prefix)
            }
            Packet::Complete => {
                core.phase(&job, Phase::Completed, None);
                core.progress(&job, r.view.total);
                save(core.clone(), job.clone()).await?;
                return Ok(());
            }
            Packet::Cancel => {
                job.record.lock().unwrap().cancel_notified = true;
                job.cancel.store(true, Ordering::Release);
                anyhow::bail!("The file transfer was cancelled");
            }
            Packet::Error(error) => {
                anyhow::bail!("{}", crate::workspace::management::status_text(error, 512))
            }
            _ => anyhow::bail!("Invalid file transfer resume position"),
        };
        let e = export.clone();
        let expected = work(&core, &job, &mut pipe, move |cancel| {
            e.prefix_with_cancel(index as u32, offset, &cancel)
        })
        .await?;
        ensure!(
            expected == prefix,
            "The receiver's saved file prefix failed verification"
        );
        core.progress(&job, complete + offset);
        let mut pending = Vec::with_capacity(CHUNKS_IN_FLIGHT);
        while offset < *size {
            let mut sent = offset;
            for _ in 0..CHUNKS_IN_FLIGHT {
                if sent == *size {
                    break;
                }
                core.check(&job)?;
                let e = export.clone();
                let position = sent;
                let bytes = work(&core, &job, &mut pipe, move |_| {
                    e.read(index as u32, position, CHUNK)
                })
                .await?;
                ensure!(
                    !bytes.is_empty() && bytes.len() <= CHUNK,
                    "The saved source export is incomplete"
                );
                let next = sent + bytes.len() as u64;
                let digest = protocol::hash(&bytes);
                pipe.send(&Packet::Chunk {
                    index: index as u32,
                    offset: sent,
                    bytes,
                    digest,
                })
                .await?;
                pending.push(next);
                sent = next;
            }
            for next in pending.drain(..) {
                match receive_packet(&mut pipe, &core, &job).await? {
                    Packet::Ack {
                        index: i,
                        offset: n,
                    } if i == index as u32 && n == next => {}
                    Packet::Cancel => {
                        job.record.lock().unwrap().cancel_notified = true;
                        job.cancel.store(true, Ordering::Release);
                        anyhow::bail!("The file transfer was cancelled");
                    }
                    Packet::Error(error) => {
                        anyhow::bail!("{}", crate::workspace::management::status_text(error, 512))
                    }
                    _ => anyhow::bail!("Invalid file transfer acknowledgement"),
                }
                offset = next;
                core.progress(&job, complete + offset);
            }
        }
        complete += *size;
    }
    core.phase(&job, Phase::Verifying, None);
    pipe.send(&Packet::Finish).await?;
    match receive_packet(&mut pipe, &core, &job).await? {
        Packet::Complete => {}
        Packet::Error(error) => {
            anyhow::bail!("{}", crate::workspace::management::status_text(error, 512))
        }
        _ => anyhow::bail!("The receiver did not confirm the completed files"),
    }
    sent(&core, &job);
    core.progress(&job, export.manifest.total);
    save(core.clone(), job).await?;
    Ok(())
}

fn sent(core: &Core, job: &Job) {
    let mut record = job.record.lock().unwrap();
    record.view.current_name = None;
    record.view.error = None;
    record.view.phase = if record.offer.is_some() && record.operation == Operation::Move {
        Phase::Verifying
    } else {
        Phase::Completed
    };
    if let Some(paste) = &mut record.view.paste {
        paste.stage = PasteStage::Delivered;
    }
    drop(record);
    core.wake();
}
