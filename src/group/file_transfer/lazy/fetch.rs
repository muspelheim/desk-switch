//! Drives receiver-side demand, verification state, and pause/resume.

use super::super::connection::retryable;
use super::super::control::queue_control;
use super::super::jobs::save;
use super::super::protocol::{Manifest, Packet};
use super::super::{Core, Direction, Job, Phase, RETRY, job_id, storage};
use super::demand::prepare_demand;
use super::moves::retry_move;
use super::{Fetch, pipe};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;

pub(in crate::group::file_transfer) fn fetch(core: &Core, id: &str) -> Option<Arc<Fetch>> {
    core.lazy
        .lock()
        .unwrap()
        .fetches
        .get(id)
        .and_then(Weak::upgrade)
}
pub(in crate::group::file_transfer) fn cleanup_started(core: &Core, id: &str) -> bool {
    fetch(core, id).is_some_and(|fetch| fetch.state.lock().unwrap().cleanup_started)
}

pub(super) fn paused(core: &Core, id: &str, value: bool) {
    if let Some(fetch) = fetch(core, id) {
        fetch.state.lock().unwrap().paused = value;
        fetch.changed.notify_all();
    }
}
pub(in crate::group::file_transfer) fn failed(
    core: &Core,
    id: &str,
    error: String,
    cancelled: bool,
) {
    if let Some(fetch) = fetch(core, id) {
        let mut state = fetch.state.lock().unwrap();
        state.error = Some(error);
        state.cancelled = cancelled;
        drop(state);
        fetch.changed.notify_all();
        if cancelled {
            for session in fetch
                .sessions
                .lock()
                .unwrap()
                .values()
                .filter_map(Weak::upgrade)
            {
                session.cancelled.store(true, Ordering::Release);
            }
        }
    }
}
pub(in crate::group::file_transfer) fn delivered(
    core: &Core,
    id: &str,
    receive: Arc<Mutex<storage::Receive>>,
) {
    if let Some(fetch) = fetch(core, id) {
        fetch.state.lock().unwrap().verified = Some(receive);
        fetch.changed.notify_all();
    }
}
pub(in crate::group::file_transfer) fn stop(core: &Core) {
    let fetches = core
        .lazy
        .lock()
        .unwrap()
        .fetches
        .values()
        .filter_map(Weak::upgrade)
        .collect::<Vec<_>>();
    for fetch in fetches {
        fetch.state.lock().unwrap().cancelled = true;
        fetch.changed.notify_all();
    }
}

/// A native handle/cache and an unfinished Move receipt outlive network delivery.
pub(in crate::group::file_transfer) fn protected_jobs(core: &Core) -> BTreeSet<String> {
    let mut state = core.lazy.lock().unwrap();
    state.fetches.retain(|_, fetch| fetch.strong_count() > 0);
    state.fetches.keys().cloned().collect()
}

pub(in crate::group::file_transfer) fn set_user_pause(core: &Core, job: &Job, value: bool) {
    let is_paused = {
        let mut record = job.record.lock().unwrap();
        record.user_paused = value;
        if !value {
            record.peer_paused = false;
        }
        record.user_paused || record.peer_paused
    };
    *job.paused.lock().unwrap() = is_paused;
    job.pause_changed.notify_all();
    job.cancelled.notify_waiters();
    let id = job.record.lock().unwrap().view.id.clone();
    if let Some(fetch) = fetch(core, &id) {
        let mut state = fetch.state.lock().unwrap();
        state.paused = is_paused;
        if !value && !state.cleanup_started {
            state.error = None;
        }
        drop(state);
        fetch.changed.notify_all();
    }
}

pub(in crate::group::file_transfer) fn resume(core: Arc<Core>, job: Arc<Job>) {
    resume_inner(core, job, true);
}

pub(in crate::group::file_transfer) fn resume_after_peer(core: Arc<Core>, job: Arc<Job>) {
    resume_inner(core, job, false);
}

fn resume_inner(core: Arc<Core>, job: Arc<Job>, notify_peer: bool) {
    set_user_pause(&core, &job, false);
    let record = job.record.lock().unwrap().clone();
    job.cancel.store(false, Ordering::Release);
    *job.retry.lock().unwrap() = Instant::now();
    if record.native_move.is_some()
        && record.move_outcome.is_none()
        && record.view.direction == Direction::Receiving
    {
        retry_move(core, job);
        return;
    }
    if record.view.direction == Direction::Receiving && record.offer.is_some() {
        core.phase(&job, Phase::Connecting, None);
        if let Some(fetch) = fetch(&core, &record.view.id) {
            tokio::spawn(async move {
                request(core, fetch).await;
            });
        } else {
            queue_control(core, job, false);
        }
    } else if record.view.direction == Direction::Sending && record.manifest.is_none() {
        let offer = record
            .offer
            .as_ref()
            .and_then(|id| core.lazy.lock().unwrap().locals.get(id).cloned());
        if let Some(offer) = offer {
            if !job.running.swap(true, Ordering::AcqRel) {
                core.phase(&job, Phase::Preparing, None);
                tokio::spawn(async move {
                    prepare_demand(core, job, offer).await;
                });
            }
        } else {
            core.phase(
                &job,
                Phase::Failed,
                Some("The copied files are unavailable. Copy them again.".into()),
            );
        }
    } else {
        core.phase(&job, Phase::Paused, None);
        if notify_peer {
            queue_control(core, job, false);
        }
    }
}

pub(in crate::group::file_transfer) async fn request(core: Arc<Core>, fetch: Arc<Fetch>) {
    let job = core.jobs.lock().unwrap().get(&fetch.id).cloned();
    let Some(job) = job else {
        return;
    };
    if job.control_running.swap(true, Ordering::AcqRel) {
        return;
    }
    struct RequestGuard(Arc<Job>);
    impl Drop for RequestGuard {
        fn drop(&mut self) {
            self.0.control_running.store(false, Ordering::Release);
        }
    }
    let _request = RequestGuard(job.clone());
    let result = async {
        let remote = fetch
            .remote
            .upgrade()
            .context("The copied file offer is unavailable")?;
        let job = core
            .jobs
            .lock()
            .unwrap()
            .get(&fetch.id)
            .cloned()
            .context("The file transfer has ended")?;
        core.check(&job)?;
        save(core.clone(), job.clone()).await?;
        let mut pipe = pipe(&core, &remote.peer, &remote.workspace).await?;
        core.check(&job)?;
        pipe.send(&Packet::PasteDemand {
            offer: remote.id.clone(),
            id: fetch.wire.clone(),
            operation: remote.operation,
            lease: fetch.lease.clone(),
        })
        .await?;
        match pipe.receive().await? {
            Packet::Queued => {
                if job.record.lock().unwrap().manifest.is_none() {
                    core.phase(&job, Phase::Preparing, None);
                }
                Ok(())
            }
            Packet::Error(error) => anyhow::bail!("{error}"),
            _ => anyhow::bail!("The other computer could not start the pasted files"),
        }
    }
    .await;
    *job.retry.lock().unwrap() = Instant::now() + RETRY;
    if let Err(error) = result {
        let job = core.jobs.lock().unwrap().get(&fetch.id).cloned();
        if let Some(job) = job {
            let phase = if retryable(&error) {
                Phase::Paused
            } else {
                Phase::Failed
            };
            core.phase(&job, phase, Some(format!("{error:#}")));
            *job.retry.lock().unwrap() = Instant::now() + RETRY;
            let _ = save(core.clone(), job).await;
        }
    }
}

pub(in crate::group::file_transfer) fn expected_manifest(
    core: &Core,
    job: &Job,
    manifest: &Manifest,
) -> Result<()> {
    let record = job.record.lock().unwrap();
    if let Some(saved) = &record.manifest {
        ensure!(saved == manifest, "The copied file manifest changed");
        return Ok(());
    }
    if let Some(offer) = &record.offer {
        let handle = job_id(offer, &record.view.peer);
        let remote = core
            .lazy
            .lock()
            .unwrap()
            .remotes
            .get(&handle)
            .cloned()
            .context("The copied file metadata is unavailable")?;
        ensure!(
            manifest.description() == remote.description,
            "The copied files changed. Copy them again before pasting."
        );
    }
    Ok(())
}

pub(in crate::group::file_transfer) async fn pause_peer(
    core: Arc<Core>,
    job: Arc<Job>,
) -> Result<()> {
    let record = job.record.lock().unwrap().clone();
    let mut pipe = pipe(&core, &record.view.peer, &record.workspace).await?;
    pipe.send(&Packet::PauseTransfer { id: record.export })
        .await?;
    ensure!(
        matches!(pipe.receive().await?, Packet::Queued),
        "The other computer could not pause the transfer"
    );
    Ok(())
}

pub(in crate::group::file_transfer) fn set_peer_pause(core: &Core, job: &Job, value: bool) {
    let is_paused = {
        let mut record = job.record.lock().unwrap();
        record.peer_paused = value;
        record.user_paused || value
    };
    *job.paused.lock().unwrap() = is_paused;
    job.pause_changed.notify_all();
    job.cancelled.notify_waiters();
    let id = job.record.lock().unwrap().view.id.clone();
    paused(core, &id, is_paused);
}
