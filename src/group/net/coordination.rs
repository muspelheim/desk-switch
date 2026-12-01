//! Owns workspace coordination state above the authenticated link adapter.

use super::{Action, actions::UpdateReceipts, connection::Internal, links::Links, service::Notify};
use crate::{
    config,
    group::{
        consensus::Engine,
        model::{Member, Workspace},
    },
};
use durability::DurableStamp;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    time::Instant,
};

mod commands;
mod delivery;
mod directory;
mod durability;
mod membership;
mod replication;
mod runtime;
mod validation;

pub(super) use runtime::run;

#[cfg(test)]
mod tests;

#[derive(Clone, Debug, Eq, PartialEq)]
struct Coordination {
    leader: Option<String>,
    writable: bool,
    online: usize,
    quorum: usize,
}

struct Control {
    own: String,
    dir: PathBuf,
    identity: config::Identity,
    local: Member,
    canonical: Workspace,
    visible: Workspace,
    observed: BTreeMap<String, Member>,
    locations: BTreeMap<String, SocketAddr>,
    engine: Option<Engine>,
    saved: Option<DurableStamp>,
    admission: Option<String>,
    links: Links,
    internal: Internal,
    notify: Notify,
    receipts: UpdateReceipts,
    actions: VecDeque<(String, Action)>,
    additions: VecDeque<Member>,
    joining: Option<(String, String)>,
    last_coordination: Option<Coordination>,
    clock: Instant,
    connected_once: bool,
    state_dirty: bool,
    auto_dirty: bool,
    directory_snapshot: BTreeMap<String, SocketAddr>,
    last_reconnect: BTreeMap<String, String>,
    #[cfg(test)]
    fail_commit_persist: bool,
}

impl Control {
    fn now(&self) -> u64 {
        self.clock.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }

    fn trusted(&self) -> BTreeSet<String> {
        self.engine
            .as_ref()
            .map(Engine::members)
            .unwrap_or_else(|| self.canonical.members.keys().cloned().collect())
    }

    fn workspace_id(&self) -> &str {
        self.engine
            .as_ref()
            .map(|engine| engine.hard_state().workspace_id.as_str())
            .unwrap_or_else(|| self.canonical.workspace_id())
    }
}
