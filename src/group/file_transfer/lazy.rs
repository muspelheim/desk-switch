//! Metadata-only clipboard offers and demand-owned native content leases.
// Native paste is implemented for Windows and Linux. On macOS these types stay
// part of the shared protocol and tests but are never constructed at runtime.
#![cfg_attr(target_os = "macos", allow(dead_code))]

mod demand;
mod fetch;
mod leases;
mod move_source;
mod moves;
mod offers;
mod provider;
mod session;
#[cfg(test)]
mod tests;

use super::Operation;
use super::{
    Core,
    protocol::{Description, Origin, Stamp},
    storage, transport,
};
use crate::group::clipboard_files::provider::{NativeConsumer, PasteIntent};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::sync::atomic::Ordering;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Condvar, Mutex, Weak, atomic::AtomicBool},
    time::{Duration, Instant},
};

pub(super) use demand::demand;
pub(super) use fetch::{
    cleanup_started, delivered, expected_manifest, failed, fetch, pause_peer, protected_jobs,
    request, resume, resume_after_peer, set_peer_pause, set_user_pause, stop,
};
pub(super) use leases::{lease_remote, local_lease, maintain};
pub(super) use move_source::{SourceMoveRequest, source_move};
pub(super) use moves::{native_result, release_move_claim, retry_move};
pub(super) use offers::{
    begin_capture, capture, disable, incoming_offer, published, retired_remote,
};

const RETIRED_OFFERS: usize = 8;
const OFFER_GRACE: Duration = Duration::from_secs(120);
const LEASE_LIFETIME: Duration = Duration::from_secs(90);
const LEASE_REFRESH: Duration = Duration::from_secs(30);

#[derive(Default)]
pub(super) struct State {
    generation: u64,
    local: Option<String>,
    locals: BTreeMap<String, Arc<LocalOffer>>,
    remote: Option<String>,
    remotes: BTreeMap<String, Arc<RemoteState>>,
    fetches: BTreeMap<String, Weak<Fetch>>,
    leases: BTreeMap<String, Weak<Lease>>,
}

struct LocalOffer {
    id: String,
    stamp: Stamp,
    operation: Operation,
    description: Description,
    selection: Mutex<Option<storage::SourceSelection>>,
    active: AtomicBool,
    retired: Mutex<Option<Instant>>,
    cut_grant: Option<String>,
    leases: Mutex<BTreeMap<(String, String), Instant>>,
    sequence: u64,
    paths: Vec<PathBuf>,
    move_claim: Mutex<Option<(String, String)>>,
}

struct RemoteState {
    id: String,
    workspace: String,
    peer: String,
    stamp: Stamp,
    operation: Operation,
    description: Description,
    active: AtomicBool,
    retired: Mutex<Option<Instant>>,
    fetch: Mutex<Option<Arc<Fetch>>>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct MoveReceipt {
    paste: String,
    consumer: NativeConsumer,
    entries: Vec<u32>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct MoveGrant {
    cut_grant: String,
    cut_roots: String,
}

struct FetchState {
    verified: Option<Arc<Mutex<storage::Receive>>>,
    error: Option<String>,
    paused: bool,
    cancelled: bool,
    cleanup_started: bool,
    cleanup_consumer: Option<NativeConsumer>,
}

pub(super) struct Fetch {
    id: String,
    wire: String,
    core: Weak<Core>,
    remote: Weak<RemoteState>,
    state: Mutex<FetchState>,
    changed: Condvar,
    sessions: Mutex<BTreeMap<String, Weak<Session>>>,
    lease: String,
}

pub(super) struct Session {
    id: String,
    fetch: Arc<Fetch>,
    intent: PasteIntent,
    cancelled: AtomicBool,
    reported: AtomicBool,
    reporting: AtomicBool,
    _lease: Option<Arc<Lease>>,
}

struct Provider {
    core: Weak<Core>,
    remote: Arc<RemoteState>,
    lease: Option<Arc<Lease>>,
}
struct Lease {
    id: String,
    core: Weak<Core>,
    remote: Arc<RemoteState>,
    refreshed: Mutex<Instant>,
}

#[cfg(test)]
pub(super) fn test_remote_state(core: &Core, handle: &str) -> Option<(Option<String>, u64, bool)> {
    let state = core.lazy.lock().unwrap();
    let remote = state.remotes.get(handle)?;
    Some((
        state.remote.clone(),
        remote.stamp.counter,
        remote.active.load(Ordering::Acquire),
    ))
}

#[cfg(test)]
pub(super) fn test_remote_count(core: &Core) -> usize {
    core.lazy.lock().unwrap().remotes.len()
}

async fn pipe(core: &Core, peer: &str, workspace: &str) -> Result<transport::Connection> {
    ensure!(
        core.allowed(workspace, peer, Origin::Send),
        "The computer is no longer trusted"
    );
    transport::connect(core.address(peer)?, &core.identity, peer, workspace).await
}
