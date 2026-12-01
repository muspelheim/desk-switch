//! Inputs that affect display routing and invalidate cached boundaries.

use super::{
    super::model::{Key, Workspace},
    Layout, configured_shared,
};
use crate::edge::NativeScreen;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Clone, Debug, PartialEq, Serialize)]
struct RoutingMember {
    key: Key,
    compatible: bool,
    binding: Option<String>,
    displays: Vec<(String, Option<NativeScreen>)>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(super) struct RoutingStamp {
    layout: Layout,
    owner: Option<Key>,
    policy: crate::edge::Policy,
    policy_revision: u64,
    members: Vec<RoutingMember>,
}
impl RoutingStamp {
    pub(super) fn capture(state: &Workspace, layout: &Layout) -> Self {
        Self {
            layout: layout.clone(),
            owner: state.confirmed_monitor.clone(),
            policy: edge_policy(state),
            policy_revision: state.edge_policy_revision,
            members: state
                .members
                .iter()
                .map(|(key, member)| RoutingMember {
                    key: key.clone(),
                    compatible: member.compatible(),
                    binding: configured_shared(state, key).then(|| member.node.monitor.id.clone()),
                    displays: member
                        .node
                        .devices
                        .displays
                        .iter()
                        .map(|display| (display.id.clone(), display.native.clone()))
                        .collect(),
                })
                .collect(),
        }
    }
    pub(super) fn matches(&self, state: &Workspace) -> bool {
        self.layout == state.layout
            && self.owner == state.confirmed_monitor
            && self.policy == edge_policy(state)
            && self.policy_revision == state.edge_policy_revision
            && self.members.len() == state.members.len()
            && self
                .members
                .iter()
                .zip(&state.members)
                .all(|(saved, (key, member))| {
                    saved.key == *key
                        && saved.compatible == member.compatible()
                        && saved.binding.as_deref()
                            == configured_shared(state, key)
                                .then_some(member.node.monitor.id.as_str())
                        && saved.displays.len() == member.node.devices.displays.len()
                        && saved
                            .displays
                            .iter()
                            .zip(&member.node.devices.displays)
                            .all(|((id, native), display)| {
                                id == &display.id && native == &display.native
                            })
                })
    }
}

impl RoutingStamp {
    pub(super) fn revision(&self) -> u64 {
        hash(&serde_json::to_vec(self).expect("Integer display routing metadata is serializable"))
    }
}

pub(super) fn hash(bytes: &[u8]) -> u64 {
    u64::from_be_bytes(Sha256::digest(bytes)[..8].try_into().unwrap()).max(1)
}

pub(super) fn edge_policy(state: &Workspace) -> crate::edge::Policy {
    crate::edge::Policy {
        dwell_ms: state.settings.edge_delay_ms,
        protect_corners: state.settings.edge_protect_corners,
        paused: state.edge_paused,
    }
}
