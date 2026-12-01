//! Loads the workspace cache and migrates legacy single-peer settings.

use crate::{
    config,
    group::model::{self, Member, MemberPreferences, Settings, Workspace},
};
use anyhow::Result;
use std::{collections::BTreeMap, net::SocketAddr, path::Path};

pub(super) fn load(dir: &Path, local: Member) -> Result<Workspace> {
    let path = dir.join("workspace.json");
    let mut state: Workspace = if path.exists() {
        serde_json::from_slice(&std::fs::read(path)?)?
    } else {
        Workspace {
            hub: local.node.key.clone(),
            authority: None,
            revision: 0,
            settings: Settings::from(&local.node.shared),
            members: BTreeMap::new(),
            phone_remotes: BTreeMap::new(),
            active_input: None,
            input_intent: None,
            input_request: 0,
            active_input_entry: None,
            activation: 0,
            active_monitor: None,
            confirmed_monitor: None,
            monitor_command: None,
            layout: Default::default(),
            active_display: None,
            display_entry: None,
            edge_paused: false,
            edge_policy_revision: 0,
        }
    };
    let mut local = local;
    if state.members.is_empty() {
        local.preferences.devices = local.node.shared.devices_for(&local.node.key);
        if let Some(level) = local.node.shared.audio_levels.get(&local.node.key) {
            local.preferences.audio = *level;
        }
    }
    if state.members.is_empty()
        && dir.join("peer").exists()
        && let Ok(peer) = config::load_peer(dir)
    {
        let key = config::hex(&peer);
        let document = std::fs::read_to_string(dir.join("desktop.toml"))
            .ok()
            .and_then(|text| toml::from_str::<toml::Value>(&text).ok());
        let previous = document.as_ref().and_then(|value| value.get("workspace"));
        let address = previous
            .and_then(|value| value.get("last_address"))
            .and_then(toml::Value::as_str)
            .and_then(|text| text.parse::<SocketAddr>().ok());
        if let Some(mut address) = address {
            address.set_port(model::PORT);
            let preferences = MemberPreferences {
                devices: local.node.shared.devices_for(&key),
                audio: local
                    .node
                    .shared
                    .audio_levels
                    .get(&key)
                    .copied()
                    .unwrap_or(MemberPreferences::default().audio),
                output: None,
            };
            let mut node = local.node.clone();
            node.key = key.clone();
            node.name = previous
                .and_then(|value| value.get("peer_name"))
                .and_then(toml::Value::as_str)
                .filter(|name| !name.is_empty())
                .unwrap_or("Linked computer")
                .into();
            node.hardware = Default::default();
            node.devices = Default::default();
            node.version = None;
            node.management = None;
            node.monitor = Default::default();
            node.shared = Default::default();
            node.ack.clear();
            node.input = None;
            node.monitor_input = None;
            node.monitor_error = None;
            node.audio_playing = false;
            node.microphone_active = false;
            node.microphone_error = None;
            node.audio_error = None;
            node.input_error = None;
            state.members.insert(
                key.clone(),
                Member {
                    node,
                    address,
                    online: false,
                    native_output: None,
                    preferences,
                    input_ready: 0,
                },
            );
            state.hub = state.hub.min(key);
        }
    }
    if let Some(saved) = state.members.get(&local.node.key) {
        local.preferences = saved.preferences.clone();
        local.input_ready = saved.input_ready;
        local.node.monitor_error = saved.node.monitor_error.clone();
    }
    state.members.insert(local.node.key.clone(), local);
    state.validate()?;
    Ok(state)
}
pub(super) fn save(dir: &Path, state: &Workspace) -> Result<()> {
    config::write_atomic(
        &dir.join("workspace.json"),
        &serde_json::to_string_pretty(state)?,
    )
}

/// A greeting reports hardware, not authority over the controller's activation
/// counter, device preferences or monitor completion. Its sender can have a
/// newer cached workspace, or come from an unrelated singleton workspace.
pub(super) fn hello_observation(state: &Workspace, mut member: Member) -> Member {
    if let Some(saved) = state.members.get(&member.node.key) {
        member.preferences = saved.preferences.clone();
        member.input_ready = saved.input_ready;
        member.node.monitor_error = saved.node.monitor_error.clone();
    } else {
        member.input_ready = 0;
        member.node.monitor_error = None;
    }
    member
}
