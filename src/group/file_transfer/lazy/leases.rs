//! Manages time-limited leases for native offers and renewal.

use super::super::protocol::{Origin, Packet};
use super::super::{Core, protocol};
use super::{LEASE_LIFETIME, LEASE_REFRESH, OFFER_GRACE, pipe};
use anyhow::{Context, Result, ensure};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};
use std::time::Instant;

/// Leases are bounded metadata capabilities. A lost release message expires;
/// an actual started transfer is retained independently by its persisted job.
pub(in crate::group::file_transfer) fn maintain(core: &Arc<Core>) {
    core.flush_pending_results();
    let (refresh, locals) = {
        let mut state = core.lazy.lock().unwrap();
        state.fetches.retain(|_, fetch| fetch.strong_count() > 0);
        state.leases.retain(|_, lease| lease.strong_count() > 0);
        let refresh = state
            .leases
            .values()
            .filter_map(Weak::upgrade)
            .filter(|lease| {
                let mut last = lease.refreshed.lock().unwrap();
                if last.elapsed() >= LEASE_REFRESH {
                    *last = Instant::now();
                    true
                } else {
                    false
                }
            })
            .collect::<Vec<_>>();
        (refresh, state.locals.values().cloned().collect::<Vec<_>>())
    };
    for offer in locals {
        offer
            .leases
            .lock()
            .unwrap()
            .retain(|_, deadline| *deadline > Instant::now());
    }
    for lease in refresh {
        let core = core.clone();
        tokio::spawn(async move {
            let _ = lease_remote(
                core,
                lease.remote.peer.clone(),
                lease.remote.id.clone(),
                lease.id.clone(),
                false,
            )
            .await;
        });
    }
}

pub(in crate::group::file_transfer) async fn lease_remote(
    core: Arc<Core>,
    peer: String,
    offer: String,
    lease: String,
    release: bool,
) -> Result<()> {
    let workspace = core.trust.lock().unwrap().workspace_id.clone();
    if !release {
        ensure!(
            core.allowed(&workspace, &peer, Origin::Clipboard),
            "Shared file clipboard is disabled"
        );
    }
    let mut pipe = pipe(&core, &peer, &workspace).await?;
    pipe.send(&if release {
        Packet::ReleaseOfferLease { offer, lease }
    } else {
        Packet::LeaseOffer { offer, lease }
    })
    .await?;
    ensure!(
        matches!(pipe.receive().await?, Packet::Queued),
        "The copied file lease is unavailable"
    );
    Ok(())
}

pub(in crate::group::file_transfer) fn local_lease(
    core: &Core,
    peer: &str,
    id: &str,
    lease: &str,
    release: bool,
) -> Result<()> {
    protocol::valid_id(lease)?;
    let offer = core
        .lazy
        .lock()
        .unwrap()
        .locals
        .get(id)
        .cloned()
        .context("These copied files are no longer available")?;
    let key = (peer.into(), lease.into());
    let mut leases = offer.leases.lock().unwrap();
    if release {
        leases.remove(&key);
        return Ok(());
    }
    leases.retain(|_, deadline| *deadline > Instant::now());
    let workspace = core.trust.lock().unwrap().workspace_id.clone();
    ensure!(
        core.allowed(&workspace, peer, Origin::Clipboard),
        "Shared file clipboard is disabled"
    );
    let grace = offer
        .retired
        .lock()
        .unwrap()
        .is_some_and(|retired| retired.elapsed() < OFFER_GRACE);
    ensure!(
        leases.contains_key(&key) || offer.active.load(Ordering::Acquire) || grace,
        "These copied files are no longer available. Copy them again."
    );
    ensure!(
        leases.len() < 256 || leases.contains_key(&key),
        "Too many copied file handles are open"
    );
    leases.insert(key, Instant::now() + LEASE_LIFETIME);
    Ok(())
}
