//! Shared fixtures for workspace policy tests.

mod input;
mod members;
mod monitor;
mod phone;
mod routing;

use super::{Member, Settings, Workspace};
use crate::{
    compatibility::Version,
    workspace::{self, AudioLevel, Node, devices},
};
use std::collections::BTreeMap;

fn key(index: usize) -> String {
    format!("{index:064x}")
}
fn device(id: &str) -> crate::audio::AudioDevice {
    crate::audio::AudioDevice {
        id: id.into(),
        name: id.into(),
        default: true,
    }
}
pub(crate) fn fixture(count: usize) -> Workspace {
    let members = (1..=count)
        .map(|index| {
            let mut inventory = devices::Inventory {
                speakers: vec![device("speakers")],
                microphones: vec![device("microphone")],
                microphone_bridges: vec![device("bridge")],
                ..Default::default()
            };
            if index == 1 {
                inventory.keyboards.push(device("keyboard"));
                inventory.mice.push(device("mouse"));
            }
            let node = Node {
                key: key(index),
                name: format!("Computer {index}"),
                version: Some(Version::current()),
                management: None,
                hardware: workspace::Hardware {
                    known: true,
                    keyboard: index == 1,
                    mouse: index == 1,
                    audio_score: if index == 2 { 99 } else { 10 },
                    microphone_score: if index == 3 { 99 } else { 10 },
                    microphone_receive: index != 3,
                    ..Default::default()
                },
                devices: inventory,
                monitor: workspace::Monitor {
                    enabled: true,
                    id: format!("display-{index}"),
                    input: Some(index as u16 + 14),
                    ..Default::default()
                },
                shared: workspace::Shared::default(),
                input: None,
                monitor_input: None,
                monitor_error: None,
                audio_playing: false,
                microphone_active: false,
                microphone_error: None,
                audio_error: None,
                input_error: None,
                ack: String::new(),
                diagnostics: Default::default(),
            };
            (
                node.key.clone(),
                Member {
                    node,
                    address: format!("127.0.0.1:{}", 46000 + index).parse().unwrap(),
                    online: true,
                    native_output: Some(AudioLevel::default()),
                    preferences: Default::default(),
                    input_ready: 0,
                },
            )
        })
        .collect();
    Workspace {
        hub: key(1),
        authority: None,
        revision: 0,
        settings: Settings::default(),
        edge_paused: false,
        edge_policy_revision: 0,
        members,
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
    }
}

fn confirm_monitor(state: &mut Workspace, writer: &str, id: Option<u64>) {
    let id = id.unwrap_or(state.activation);
    if let Some(command) = state.monitor_command.as_ref().filter(|command| {
        command.id == id && command.result.is_none() && command.interrupted.is_none()
    }) {
        let destination = command.destination.clone();
        state.monitor_prepared(&destination, id, None).unwrap();
    }
    state.monitor_result(writer, id, None).unwrap();
}
