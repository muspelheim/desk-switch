//! Translates workspace routing into native worker specifications without I/O.

use super::{Kind, Spec};
use crate::{
    config,
    group::model::{Member, Workspace},
    workspace::{self, hardware::InputEndpoint},
};
use anyhow::{Context, Result};
use std::collections::BTreeMap;

fn endpoint(member: &Member, port: u16) -> String {
    let mut address = member.address;
    address.set_port(port);
    address.to_string()
}
fn microphone_port(state: &Workspace, destination: &str) -> Result<u16> {
    let offset = state
        .members
        .keys()
        .position(|key| key == destination)
        .context("Unknown microphone receiver")?;
    u16::try_from(49_000usize + offset).context("No available microphone TCP port")
}
fn device_arg(args: &mut Vec<String>, flag: &str, device: &Option<String>) {
    if let Some(device) = device {
        args.extend([flag.into(), device.clone()]);
    }
}

#[cfg(test)]
pub(super) fn desired(
    state: &Workspace,
    own: &str,
    inputs: &[InputEndpoint],
    cursor: bool,
) -> Result<BTreeMap<String, Spec>> {
    desired_with_routes(
        state,
        own,
        inputs,
        cursor,
        crate::group::layout::routes_for(state, own),
    )
}

pub(super) fn desired_with_routes(
    state: &Workspace,
    own: &str,
    inputs: &[InputEndpoint],
    cursor: bool,
    edge_routes: crate::edge::Routes,
) -> Result<BTreeMap<String, Spec>> {
    let mut result = BTreeMap::new();
    let Some(local) = state.members.get(own).filter(|member| member.compatible()) else {
        return Ok(result);
    };
    let plan = state.plan();
    let routes = state.routes(own);
    let choices = &local.preferences.devices;
    let blank = |name: String, peer: String, kind, args| Spec {
        name,
        peer,
        kind,
        input_role: None,
        args,
        capture: Vec::new(),
        keyboard: None,
        mouse: None,
        sharing: if kind == Kind::Input {
            config::InputSharing {
                keyboard: state.settings.keyboard_enabled,
                mouse: state.settings.mouse_enabled,
            }
        } else {
            config::InputSharing::default()
        },
        cursor: kind == Kind::Input && cursor,
        edge: kind == Kind::Input && state.settings.edge && state.settings.mouse_enabled,
        // Boundaries are temporarily cleared during a handoff. Keep the same
        // backend until the actual edge configuration or requested entry changes.
        #[cfg(target_os = "linux")]
        absolute_input: kind == Kind::Input
            && ((state.settings.edge && state.settings.mouse_enabled && state.layout.revision > 0)
                || state.active_input.as_deref() == Some(own) && state.display_entry.is_some()),
        routes: if kind == Kind::Input {
            edge_routes.clone()
        } else {
            Default::default()
        },
        entry: None,
        display_entry: None,
        generation: state.activation,
        desired_remote: false,
        input_returned: state.input_intent == plan.input && state.active_input == plan.input,
        input_request: state.input_request,
        activate: false,
        native: None,
    };
    if let Some(source) = plan.input.as_ref() {
        let host = source == own;
        let peer = if host {
            state
                .active_input
                .as_ref()
                .filter(|key| key.as_str() != own)
                .and_then(|key| state.members.get(key))
                .filter(|member| member.compatible())
                .or_else(|| {
                    state
                        .members
                        .values()
                        .find(|member| member.node.key != own && member.compatible())
                })
        } else {
            state.members.get(source)
        };
        if let Some(peer) = peer {
            let address = if host {
                endpoint(peer, workspace::INPUT_PORT)
            } else {
                "[::]:45876".into()
            };
            let mut spec = blank(
                "input".into(),
                peer.node.key.clone(),
                Kind::Input,
                vec![
                    "run".into(),
                    "--role".into(),
                    if host { "host" } else { "receiver" }.into(),
                    address,
                ],
            );
            spec.input_role = Some(if host {
                config::Role::Host
            } else {
                config::Role::Receiver
            });
            spec.desired_remote = host && state.active_input.as_ref() == Some(&peer.node.key);
            spec.activate = spec.desired_remote
                && peer.input_ready == state.activation
                && peer.node.monitor_error.is_none();
            spec.entry = host.then_some(state.active_input_entry).flatten();
            spec.display_entry = host.then_some(state.display_entry).flatten();
            for input in inputs {
                let keyboard = input.keyboard
                    && choices
                        .keyboard
                        .as_ref()
                        .is_none_or(|id| id == &input.info.id);
                let mouse =
                    input.mouse && choices.mouse.as_ref().is_none_or(|id| id == &input.info.id);
                if (keyboard || mouse) && !spec.capture.contains(&input.path) {
                    spec.capture.push(input.path.clone());
                }
                if keyboard && spec.keyboard.is_none() {
                    spec.keyboard = Some(input.path.clone());
                }
                if mouse && spec.mouse.is_none() {
                    spec.mouse = Some(input.path.clone());
                }
            }
            result.insert(spec.name.clone(), spec);
        }
    }
    if let Some(output) = plan.audio.as_ref() {
        if output == own {
            for member in routes
                .audio_sources
                .iter()
                .filter_map(|route| state.members.get(&route.key))
            {
                let level = member.preferences.audio;
                let mut args = vec![
                    "audio".into(),
                    "play".into(),
                    endpoint(member, workspace::AUDIO_PORT),
                    "--volume".into(),
                    level.volume.to_string(),
                ];
                if level.muted {
                    args.push("--mute".into());
                }
                device_arg(&mut args, "--output", &choices.speaker);
                let mut spec = blank(
                    format!("audio-receive-{}", member.node.key),
                    member.node.key.clone(),
                    Kind::AudioReceive,
                    args,
                );
                spec.native = local.preferences.output;
                result.insert(spec.name.clone(), spec);
            }
        } else {
            let mut args = vec!["audio".into(), "serve".into(), "[::]:45877".into()];
            device_arg(&mut args, "--source", &choices.speaker);
            let spec = blank("audio-send".into(), output.clone(), Kind::AudioSend, args);
            result.insert(spec.name.clone(), spec);
        }
    }
    if let Some(binding) = plan.microphone.as_ref() {
        if binding.computer == own {
            for member in routes
                .microphone_targets
                .iter()
                .filter_map(|route| state.members.get(&route.key))
            {
                let args = vec![
                    "microphone".into(),
                    "serve".into(),
                    format!("[::]:{}", microphone_port(state, &member.node.key)?),
                    "--source".into(),
                    binding.device.clone(),
                ];
                let spec = blank(
                    format!("microphone-send-{}", member.node.key),
                    member.node.key.clone(),
                    Kind::MicrophoneSend,
                    args,
                );
                result.insert(spec.name.clone(), spec);
            }
        } else if local.node.hardware.microphone_receive {
            let owner = &state.members[&binding.computer];
            let mut args = vec![
                "microphone".into(),
                "play".into(),
                endpoint(owner, microphone_port(state, own)?),
                "--volume".into(),
                if state.settings.microphone_level.muted {
                    0
                } else {
                    state.settings.microphone_level.volume
                }
                .to_string(),
            ];
            device_arg(&mut args, "--output", &choices.microphone_bridge);
            let spec = blank(
                "microphone-receive".into(),
                binding.computer.clone(),
                Kind::MicrophoneReceive,
                args,
            );
            result.insert(spec.name.clone(), spec);
        }
    }
    Ok(result)
}

/// Compares settings that need a worker restart. Runtime controls are sent over stdin.
pub(super) fn equivalent(current: &Spec, wanted: &Spec) -> bool {
    if current.name != wanted.name
        || current.peer != wanted.peer
        || current.kind != wanted.kind
        || current.input_role != wanted.input_role
        || current.capture != wanted.capture
        || current.keyboard != wanted.keyboard
        || current.mouse != wanted.mouse
        || current.sharing != wanted.sharing
    {
        return false;
    }
    #[cfg(target_os = "linux")]
    if current.absolute_input != wanted.absolute_input {
        return false;
    }
    if matches!(current.kind, Kind::AudioReceive | Kind::MicrophoneReceive) {
        launch_args(&current.args).eq(launch_args(&wanted.args))
    } else {
        current.args == wanted.args
    }
}

fn launch_args(args: &[String]) -> impl Iterator<Item = &str> {
    let mut args = args.iter().map(String::as_str);
    std::iter::from_fn(move || {
        while let Some(value) = args.next() {
            match value {
                "--volume" => {
                    args.next();
                }
                "--mute" => {}
                _ => return Some(value),
            }
        }
        None
    })
}

#[cfg(test)]
mod tests;
