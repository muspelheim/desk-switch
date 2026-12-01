//! Receives and verifies files, then publishes saved clipboard bundles.

use super::connection::{receive_packet, work};
use super::jobs::save;
use super::protocol::{CHUNK, Kind, Manifest, Origin, Packet};
use super::{ClipboardEvent, Core, Direction, Job, PasteStage, Phase, lazy, storage, transport};
use anyhow::{Context, Result, ensure};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub(super) async fn receive_inner(
    core: Arc<Core>,
    job: Arc<Job>,
    pipe: &mut transport::Connection,
    manifest: Manifest,
) -> Result<()> {
    core.check(&job)?;
    let r = job.record.lock().unwrap().clone();
    let m = manifest.clone();
    let peer = r.view.peer.clone();
    let workspace = r.workspace.clone();
    let base = core.receive_base(&r);
    let receive = work(&core, &job, pipe, move |_| {
        storage::Receive::open(&base, m, &peer, &workspace)
    })
    .await?;
    let receive = Arc::new(Mutex::new(receive));
    if receive.lock().unwrap().is_complete() {
        let receiver = receive.clone();
        let paths = work(&core, &job, pipe, move |cancel| {
            receiver.lock().unwrap().finish_with_cancel(&cancel)
        })
        .await?;
        return complete_receive(core, job, pipe, paths, manifest.total, receive).await;
    }
    pipe.send(&Packet::Accepted).await?;
    core.phase(&job, Phase::Transferring, None);
    let mut complete = 0_u64;
    for (index, entry) in manifest.entries.iter().enumerate() {
        let Kind::File { size, .. } = &entry.kind else {
            continue;
        };
        job.record.lock().unwrap().view.current_name = entry.path.last().cloned();
        let receiver = receive.clone();
        let (mut offset, prefix) = work(&core, &job, pipe, move |cancel| {
            receiver
                .lock()
                .unwrap()
                .position_with_cancel(index as u32, &cancel)
        })
        .await?;
        ensure!(offset <= *size, "Invalid saved file transfer offset");
        core.progress(&job, complete + offset);
        pipe.send(&Packet::Ready {
            index: index as u32,
            offset,
            prefix,
        })
        .await?;
        while offset < *size {
            match receive_packet(pipe, &core, &job).await? {
                Packet::Chunk {
                    index: i,
                    offset: position,
                    bytes,
                    digest,
                } if i == index as u32
                    && position == offset
                    && !bytes.is_empty()
                    && bytes.len() <= CHUNK
                    && offset + bytes.len() as u64 <= *size =>
                {
                    let receiver = receive.clone();
                    let next = work(&core, &job, pipe, move |_| {
                        receiver.lock().unwrap().write(i, position, &bytes, &digest)
                    })
                    .await?;
                    offset = next;
                    pipe.send(&Packet::Ack { index: i, offset }).await?;
                    core.progress(&job, complete + offset);
                }
                Packet::Cancel => {
                    job.record.lock().unwrap().cancel_notified = true;
                    job.cancel.store(true, Ordering::Release);
                    anyhow::bail!("The file transfer was cancelled");
                }
                _ => anyhow::bail!("Invalid file transfer chunk"),
            }
        }
        complete += *size;
    }
    ensure!(
        matches!(receive_packet(pipe, &core, &job).await?, Packet::Finish),
        "The file transfer did not finish cleanly"
    );
    core.phase(&job, Phase::Verifying, None);
    core.check(&job)?;
    let receiver = receive.clone();
    let paths = work(&core, &job, pipe, move |cancel| {
        receiver.lock().unwrap().finish_with_cancel(&cancel)
    })
    .await?;
    complete_receive(core, job, pipe, paths, manifest.total, receive).await
}
async fn complete_receive(
    core: Arc<Core>,
    job: Arc<Job>,
    pipe: &mut transport::Connection,
    paths: Vec<PathBuf>,
    total: u64,
    receive: Arc<Mutex<storage::Receive>>,
) -> Result<()> {
    let r = job.record.lock().unwrap().clone();
    let native = r.offer.is_some() && r.view.paste.is_some();
    let publish = !native
        && r.view.origin == Origin::Clipboard
        && !job.cancel.load(Ordering::Acquire)
        && job.reserved.load(Ordering::Acquire)
        && !r.view.clipboard_skipped
        && core.allowed(&r.workspace, &r.view.peer, r.view.origin)
        && r.stamp.as_ref() == core.latest.lock().unwrap().as_ref();
    {
        let mut record = job.record.lock().unwrap();
        record.view.paths = if native { vec![] } else { paths.clone() };
        record.view.bytes = total;
        record.view.current_name = None;
        record.view.clipboard_pending = publish;
        record.view.clipboard_skipped = r.view.origin == Origin::Clipboard && !publish;
    }
    if native {
        {
            let mut record = job.record.lock().unwrap();
            record.view.phase = if record
                .view
                .paste
                .as_ref()
                .is_some_and(|paste| paste.reports_completion)
            {
                Phase::Verifying
            } else {
                Phase::Completed
            };
            record.view.clipboard_skipped = false;
            if let Some(paste) = &mut record.view.paste {
                paste.stage = PasteStage::Delivered;
            }
        }
        lazy::delivered(&core, &r.view.id, receive);
        core.wake();
    } else {
        core.phase(&job, Phase::Completed, None);
    }
    save(core.clone(), job.clone()).await?;
    if publish && !job.cancel.load(Ordering::Acquire) {
        core.clipboard_event(ClipboardEvent::Ready(r.view.id, paths));
    } else if publish {
        {
            let mut record = job.record.lock().unwrap();
            record.view.clipboard_pending = false;
            record.view.clipboard_skipped = true;
        }
        save(core.clone(), job).await?;
    }
    pipe.send(&Packet::Complete).await?;
    Ok(())
}

pub(super) async fn publish_saved(core: Arc<Core>, job: Arc<Job>) -> Result<()> {
    let r = job.record.lock().unwrap().clone();
    ensure!(
        r.view.phase == Phase::Completed
            && r.view.direction == Direction::Receiving
            && r.view.origin == Origin::Clipboard,
        "Only received clipboard files can be copied again"
    );
    ensure!(
        core.allowed(&r.workspace, &r.view.peer, r.view.origin),
        "Enable shared clipboard before copying received files"
    );
    job.cancel.store(false, Ordering::Release);
    job.reserved.store(true, Ordering::Release);
    {
        let mut record = job.record.lock().unwrap();
        record.view.clipboard_pending = true;
        record.view.clipboard_skipped = false;
        record.view.error = None;
    }
    core.clipboard_event(ClipboardEvent::Begin(r.view.id.clone()));
    let c = core.clone();
    let j = job.clone();
    let result = tokio::task::spawn_blocking(move || {
        let manifest = r
            .manifest
            .context("The received file manifest is unavailable")?;
        let mut receive =
            storage::Receive::open(&c.downloads, manifest, &r.view.peer, &r.workspace)?;
        receive.finish_with_cancel(&j.cancel)
    })
    .await?;
    match result {
        Ok(paths) if !job.cancel.load(Ordering::Acquire) => {
            let id = job.record.lock().unwrap().view.id.clone();
            core.clipboard_event(ClipboardEvent::Ready(id, paths));
        }
        result => {
            let mut r = job.record.lock().unwrap();
            r.view.clipboard_pending = false;
            r.view.clipboard_skipped = true;
            if let Err(error) = result {
                r.view.error = Some(format!("{error:#}"));
            }
            drop(r);
            core.wake();
        }
    }
    save(core, job).await
}
