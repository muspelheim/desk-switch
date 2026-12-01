//! Captures selections and manages local and remote clipboard offers.

use super::super::protocol::{Description, Operation, Origin, Packet, Stamp};
use super::super::{ClipboardEvent, Core, MAX_JOBS, job_id, new_id, protocol, storage, transport};
use super::{LocalOffer, OFFER_GRACE, Provider, RETIRED_OFFERS, RemoteState, pipe};
use crate::group::clipboard_files::Selection;
use crate::group::clipboard_files::provider::RemoteOffer;
use anyhow::{Result, ensure};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn retire_local(core: &Arc<Core>) {
    let retired = {
        let mut lazy = core.lazy.lock().unwrap();
        lazy.generation = lazy.generation.wrapping_add(1);
        lazy.local
            .take()
            .and_then(|id| lazy.locals.get(&id).cloned())
    };
    if let Some(offer) = retired {
        offer.active.store(false, Ordering::Release);
        *offer.retired.lock().unwrap() = Some(Instant::now());
        let trust = core.trust.lock().unwrap().clone();
        for peer in trust.peers.keys().cloned().collect::<Vec<_>>() {
            let core = core.clone();
            let id = offer.id.clone();
            let workspace = trust.workspace_id.clone();
            tokio::spawn(async move {
                if let Ok(mut pipe) = pipe(&core, &peer, &workspace).await {
                    let _ = pipe.send(&Packet::RetireOffer { id }).await;
                }
            });
        }
    }
}

pub(in crate::group::file_transfer) fn begin_capture(core: &Arc<Core>) -> u64 {
    retire_local(core);
    let mut state = core.lazy.lock().unwrap();
    if let Some(old) = state
        .remote
        .take()
        .and_then(|id| state.remotes.get(&id).cloned())
    {
        old.active.store(false, Ordering::Release);
        *old.retired.lock().unwrap() = Some(Instant::now());
    }
    state.generation
}

pub(in crate::group::file_transfer) fn disable(core: &Arc<Core>) {
    retire_local(core);
    let mut state = core.lazy.lock().unwrap();
    state.remote = None;
    for offer in state.remotes.values() {
        offer.active.store(false, Ordering::Release);
        *offer.retired.lock().unwrap() = Some(Instant::now());
    }
}

pub(in crate::group::file_transfer) async fn capture(
    core: Arc<Core>,
    selected: Option<Selection>,
    generation: u64,
) -> Result<()> {
    if core.lazy.lock().unwrap().generation != generation {
        return Ok(());
    }
    let Some(selected) = selected.filter(|selection| !selection.paths.is_empty()) else {
        return Ok(());
    };
    let trust = core.trust.lock().unwrap().clone();
    if !trust.clipboard_enabled || trust.workspace_id.is_empty() {
        return Ok(());
    }
    let stamp = core.stamp(&trust.own);
    let paths = selected.paths.clone();
    let inventory = tokio::task::spawn_blocking(move || {
        storage::SourceSelection::capture(&paths, &AtomicBool::new(false))
    })
    .await??;
    let cut_grant = if selected.operation == Operation::Move {
        inventory.cut_root_digest()?;
        Some(new_id()?)
    } else {
        None
    };
    let offer = Arc::new(LocalOffer {
        id: new_id()?,
        stamp,
        operation: selected.operation,
        description: inventory.description.clone(),
        selection: Mutex::new(Some(inventory)),
        active: AtomicBool::new(true),
        retired: Mutex::new(None),
        cut_grant,
        leases: Mutex::new(BTreeMap::new()),
        sequence: selected.sequence,
        paths: selected.paths,
        move_claim: Mutex::new(None),
    });
    {
        let mut state = core.lazy.lock().unwrap();
        if state.generation != generation || !core.trust.lock().unwrap().clipboard_enabled {
            return Ok(());
        }
        let mut retired = state
            .locals
            .values()
            .filter(|offer| {
                !offer.active.load(Ordering::Acquire)
                    && offer.leases.lock().unwrap().is_empty()
                    && offer.move_claim.lock().unwrap().is_none()
            })
            .map(|offer| (offer.stamp.clone(), offer.id.clone()))
            .collect::<Vec<_>>();
        retired.sort();
        for (_, id) in retired.into_iter().rev().skip(RETIRED_OFFERS) {
            state.locals.remove(&id);
        }
        ensure!(
            state.locals.len() < MAX_JOBS,
            "Finish active file operations before sharing another selection"
        );
        state.local = Some(offer.id.clone());
        state.locals.insert(offer.id.clone(), offer.clone());
    }
    *core.error.lock().unwrap() = None;
    for peer in trust
        .peers
        .iter()
        .filter(|(_, peer)| peer.online)
        .map(|(key, _)| key.clone())
        .collect::<Vec<_>>()
    {
        let c = core.clone();
        let offer = offer.clone();
        let workspace = trust.workspace_id.clone();
        tokio::spawn(async move {
            let result = async {
                let mut pipe = pipe(&c, &peer, &workspace).await?;
                pipe.send(&Packet::ClipboardOffer {
                    id: offer.id.clone(),
                    description: offer.description.clone(),
                    stamp: offer.stamp.clone(),
                    operation: offer.operation,
                })
                .await?;
                ensure!(
                    matches!(pipe.receive().await?, Packet::Queued),
                    "The other computer could not offer copied files"
                );
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if let Err(error) = result {
                c.note(format!("Shared files with another computer: {error:#}"));
            }
        });
    }
    Ok(())
}

pub(in crate::group::file_transfer) async fn incoming_offer(
    core: Arc<Core>,
    peer: String,
    id: String,
    description: Description,
    stamp: Stamp,
    operation: Operation,
    pipe: &mut transport::Connection,
) -> Result<()> {
    protocol::valid_id(&id)?;
    description.validate()?;
    ensure!(
        stamp.author == peer && stamp.counter > 0,
        "Invalid copied file author"
    );
    let trust = core.trust.lock().unwrap().clone();
    ensure!(
        core.allowed(&trust.workspace_id, &peer, Origin::Clipboard),
        "Shared file clipboard is disabled"
    );
    let stale = {
        let mut latest = core.latest.lock().unwrap();
        if latest.as_ref().is_some_and(|current| current > &stamp) {
            true
        } else {
            *latest = Some(stamp.clone());
            false
        }
    };
    if stale {
        pipe.send(&Packet::Queued).await?;
        return Ok(());
    }
    let handle = job_id(&id, &peer);
    let existing = core.lazy.lock().unwrap().remotes.get(&handle).cloned();
    if let Some(existing) = existing {
        ensure!(
            existing.stamp == stamp
                && existing.description == description
                && existing.operation == operation,
            "A copied file offer was reused"
        );
        pipe.send(&Packet::Queued).await?;
        return Ok(());
    }
    let offer = Arc::new(RemoteState {
        id,
        workspace: trust.workspace_id,
        peer,
        stamp,
        operation,
        description,
        active: AtomicBool::new(true),
        retired: Mutex::new(None),
        fetch: Mutex::new(None),
    });
    register_remote_offer(&core, &handle, &offer)?;
    let provider = Arc::new(Provider {
        core: Arc::downgrade(&core),
        remote: offer.clone(),
        lease: None,
    });
    core.clipboard_event(ClipboardEvent::Offer(RemoteOffer {
        id: handle,
        description: offer.description.clone(),
        operation,
        provider,
    }));
    pipe.send(&Packet::Queued).await?;
    Ok(())
}

pub(super) fn register_remote_offer(
    core: &Core,
    handle: &str,
    offer: &Arc<RemoteState>,
) -> Result<()> {
    let expired;
    {
        let mut state = core.lazy.lock().unwrap();
        ensure!(
            !state.remotes.contains_key(handle),
            "The copied offer is already being registered"
        );
        if let Some(previous) = state
            .remote
            .take()
            .and_then(|old| state.remotes.get(&old).cloned())
        {
            previous.active.store(false, Ordering::Release);
            *previous.retired.lock().unwrap() = Some(Instant::now());
        }
        expired = state
            .remotes
            .extract_if(.., |_, remote| {
                !remote.active.load(Ordering::Acquire)
                    && remote
                        .retired
                        .lock()
                        .unwrap()
                        .is_some_and(|retired| retired.elapsed() >= OFFER_GRACE)
                    && Arc::strong_count(remote) == 1
            })
            .collect::<Vec<_>>();
        ensure!(
            state.remotes.len() < MAX_JOBS,
            "Too many copied file providers are still in use"
        );
        state.remote = Some(handle.into());
        state.remotes.insert(handle.into(), offer.clone());
    }
    // An evicted offer can own the last Fetch, whose cache cleanup locks lazy.
    drop(expired);
    Ok(())
}

pub(in crate::group::file_transfer) fn retired_remote(core: &Core, peer: &str, id: &str) {
    let mut state = core.lazy.lock().unwrap();
    let handle = job_id(id, peer);
    if let Some(offer) = state.remotes.get(&handle) {
        offer.active.store(false, Ordering::Release);
        *offer.retired.lock().unwrap() = Some(Instant::now());
    }
    if state.remote.as_ref() == Some(&handle) {
        state.remote = None;
    }
}

pub(in crate::group::file_transfer) fn published(core: &Arc<Core>, id: &str, accepted: bool) {
    let remote = core.lazy.lock().unwrap().remotes.get(id).cloned();
    if let Some(remote) = remote {
        if accepted {
            retire_local(core);
        } else {
            remote.active.store(false, Ordering::Release);
            *remote.retired.lock().unwrap() = Some(Instant::now());
        }
    }
}

pub(super) fn retire_consumed(core: &Arc<Core>, id: &str, moved: bool) {
    let mut state = core.lazy.lock().unwrap();
    let source = state.locals.get(id).cloned();
    if let Some(source) = &source {
        source.active.store(false, Ordering::Release);
        *source.retired.lock().unwrap() = Some(Instant::now());
        *source.move_claim.lock().unwrap() = None;
    }
    if state.local.as_deref() == Some(id) {
        state.local = None;
    }
    drop(state);
    if moved && let Some(source) = source {
        tokio::task::spawn_blocking(move || {
            let _ =
                crate::group::clipboard_files::clear_cut_if_current(&source.paths, source.sequence);
        });
    }
    let trust = core.trust.lock().unwrap().clone();
    for peer in trust.peers.keys().cloned().collect::<Vec<_>>() {
        let core = core.clone();
        let id = id.to_owned();
        let workspace = trust.workspace_id.clone();
        tokio::spawn(async move {
            if let Ok(mut pipe) = pipe(&core, &peer, &workspace).await {
                let _ = pipe.send(&Packet::RetireOffer { id }).await;
            }
        });
    }
}
