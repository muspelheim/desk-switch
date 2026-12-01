use super::{Kind, desired, endpoint, equivalent, microphone_port};
use crate::workspace::{self, AudioLevel};
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6};

#[test]
fn arranging_a_third_display_updates_routes_without_restarting_input_and_carries_exact_entry() {
    use crate::{
        edge::{Crossing, NativeScreen, ScreenRect, Side},
        group::layout::{self, Point},
    };
    let mut state = crate::group::model::tests::fixture(3);
    let source = state.plan().input.unwrap();
    let keys = state.members.keys().cloned().collect::<Vec<_>>();
    for (index, member) in state.members.values_mut().enumerate() {
        member.node.monitor.enabled = false;
        member.node.devices.displays = vec![workspace::devices::Display {
            id: format!("ordinary-{index}"),
            name: format!("Display {index}"),
            fingerprint: String::new(),
            native: Some(NativeScreen {
                native_id: format!("native-{index}"),
                rect: ScreenRect {
                    x: 0,
                    y: 0,
                    width: 1920,
                    height: 1080,
                },
                epoch: index as u64 + 1,
            }),
        }];
    }
    state.active_input = Some(source.clone());
    state.settings.edge = true;
    let mut arrangement = layout::draft(&state);
    for (index, key) in keys.iter().enumerate() {
        arrangement.positions.insert(
            key.clone(),
            Point {
                x: index as i32 * 1920,
                y: 0,
            },
        );
    }
    state.set_layout(0, arrangement).unwrap();
    let original = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert_eq!(original.routes.boundaries.len(), 1);
    assert_eq!(original.routes.boundaries[0].side, Side::Right);
    #[cfg(target_os = "linux")]
    {
        assert!(original.absolute_input);
        let mut pending = original.clone();
        pending.routes.boundaries.clear();
        assert!(equivalent(&pending, &original));
        pending.absolute_input = false;
        assert!(!equivalent(&pending, &original));
    }

    let mut arrangement = state.layout.clone();
    arrangement
        .positions
        .insert(keys[2].clone(), Point { x: 0, y: 1080 });
    state
        .set_layout(state.layout.revision, arrangement)
        .unwrap();
    let changed = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(
        equivalent(&original, &changed),
        "Applying positions must keep the authenticated native input worker"
    );
    assert_ne!(original.routes, changed.routes);
    let bottom = changed
        .routes
        .boundaries
        .iter()
        .find(|boundary| boundary.side == Side::Bottom)
        .unwrap();
    let activation = layout::resolve_crossing(
        &state,
        &source,
        Crossing {
            revision: changed.routes.revision,
            activation: state.activation,
            boundary: bottom.id,
            position: 20_000,
        },
    )
    .unwrap()
    .unwrap();
    let entry = activation.entry;
    assert_eq!(entry.side, Side::Top);
    assert_eq!(entry.geometry, 3);
    state
        .activate_display(&source, activation.target, Some(entry))
        .unwrap();
    let routed = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert_eq!(routed.peer, keys[2]);
    assert!(routed.activate);
    assert_eq!(routed.display_entry, Some(entry));
    assert!(routed.entry.is_none());
    assert!(
        state.monitor_command.is_none(),
        "An ordinary display must not select a monitor port"
    );
}

#[test]
fn receiver_authentication_and_monitor_generations_never_request_emergency_return() {
    use crate::lifecycle::InputStatus;
    let mut state = crate::group::model::tests::fixture(2);
    let source = state.plan().input.unwrap();
    let receiver = state
        .members
        .keys()
        .find(|key| *key != &source)
        .unwrap()
        .clone();
    let original = desired(&state, &receiver, &[], true).unwrap()["input"].clone();
    let mut switched = true;
    for generation in 1..=7 {
        state.activation = generation;
        state.active_input = Some(receiver.clone());
        let member = state.members.get_mut(&receiver).unwrap();
        member.input_ready = generation;
        member.node.monitor_error = (generation == 7).then(|| "DDCRC_RETRIES(EIO)".into());
        let wanted = desired(&state, &receiver, &[], true).unwrap();
        let spec = &wanted["input"];
        assert!(!spec.input_host() && !spec.desired_remote && !spec.activate);
        assert!(
            equivalent(&original, spec),
            "monitor state must not restart the authenticated receiver"
        );
        // Receivers report Peer at authentication and Here when input is active.
        for status in [InputStatus::Peer, InputStatus::Here, InputStatus::Peer] {
            switched = spec.switched_after_generation(Some(status), switched);
            assert!(!switched);
            assert!(!spec.return_host_input(switched));
        }
        assert!(
            !spec.return_host_input(true),
            "even stale host bookkeeping must never send emergency to a receiver"
        );
    }
}

#[test]
fn host_keeps_forwarding_while_monitor_state_changes_and_returns_only_to_its_owner() {
    use crate::lifecycle::InputStatus;
    let mut state = crate::group::model::tests::fixture(2);
    let source = state.plan().input.unwrap();
    let receiver = state
        .members
        .keys()
        .find(|key| *key != &source)
        .unwrap()
        .clone();
    state.active_input = Some(receiver.clone());
    state.activation = 5;
    state.members.get_mut(&receiver).unwrap().input_ready = 5;
    let active = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(active.input_host() && active.activate);
    let mut switched = active.switched_after_generation(Some(InputStatus::Peer), true);
    assert!(switched && !active.return_host_input(switched));

    state.activation = 6;
    let waiting = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(!waiting.activate && equivalent(&active, &waiting));
    switched = waiting.switched_after_generation(Some(InputStatus::Peer), switched);
    assert!(switched && !waiting.return_host_input(switched));

    let member = state.members.get_mut(&receiver).unwrap();
    member.input_ready = 6;
    member.node.monitor_error = Some("DDCRC_RETRIES(EIO)".into());
    let failed = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(!failed.activate && equivalent(&active, &failed));
    switched = failed.switched_after_generation(Some(InputStatus::Peer), switched);
    assert!(switched && !failed.return_host_input(switched));

    state.active_input = Some(source.clone());
    state.activation = 7;
    let returned = desired(&state, &source, &[], true).unwrap()["input"].clone();
    assert!(equivalent(&active, &returned));
    switched = returned.switched_after_generation(Some(InputStatus::Peer), switched);
    assert!(returned.return_host_input(switched));
    switched = returned.switched_after_generation(Some(InputStatus::Here), false);
    assert!(!returned.return_host_input(switched));
}

#[test]
fn scoped_ipv6_peers_keep_their_interfaces_for_input_audio_and_microphone_links() {
    let mut state = crate::group::model::tests::fixture(4);
    state.settings.microphone_enabled = true;
    state.bind_microphone();
    for (index, member) in state.members.values_mut().enumerate() {
        member.address = SocketAddr::V6(SocketAddrV6::new(
            "fe80::1".parse::<Ipv6Addr>().unwrap(),
            46_000 + index as u16,
            0,
            11 + index as u32,
        ));
    }
    let source = state.plan().input.unwrap();
    let output = state.plan().audio.unwrap();
    state.active_input = Some(output.clone());
    let inputs = desired(&state, &source, &[], true).unwrap();
    let target = inputs["input"].args[3].parse::<SocketAddr>().unwrap();
    assert_eq!(target, {
        let mut address = state.members[&output].address;
        address.set_port(workspace::INPUT_PORT);
        address
    });
    let outputs = desired(&state, &output, &[], true).unwrap();
    for spec in outputs
        .values()
        .filter(|spec| spec.kind == Kind::AudioReceive)
    {
        let address = spec.args[2].parse::<SocketAddr>().unwrap();
        assert_eq!(address, {
            let mut address = state.members[&spec.peer].address;
            address.set_port(workspace::AUDIO_PORT);
            address
        });
    }
    let microphone = &inputs["microphone-receive"];
    assert_eq!(microphone.args[2].parse::<SocketAddr>().unwrap(), {
        let mut address = state.members[&microphone.peer].address;
        address.set_port(microphone_port(&state, &source).unwrap());
        address
    });
}

#[test]
fn input_targets_wait_for_matching_monitor_generation_and_keep_one_native_link() {
    let mut state = crate::group::model::tests::fixture(4);
    let source = state.plan().input.unwrap();
    state.activation = 7;
    state.settings.edge = true;
    state.active_input_entry = Some(32_767);
    for target in state
        .members
        .keys()
        .filter(|key| *key != &source)
        .cloned()
        .collect::<Vec<_>>()
    {
        state.active_input = Some(target.clone());
        let waiting = desired(&state, &source, &[], true).unwrap();
        let spec = &waiting["input"];
        assert!(spec.desired_remote && !spec.activate);
        assert_eq!(spec.peer, target);
        assert_eq!(
            spec.args[3],
            endpoint(&state.members[&target], workspace::INPUT_PORT)
        );
        assert_eq!(spec.entry, Some(32_767));
        state.members.get_mut(&target).unwrap().input_ready = state.activation;
        let ready = desired(&state, &source, &[], true).unwrap();
        assert!(ready["input"].activate);
        assert!(equivalent(spec, &ready["input"]));
        state.members.get_mut(&target).unwrap().node.monitor_error =
            Some("DDC command failed".into());
        assert!(
            !desired(&state, &source, &[], true).unwrap()["input"].activate,
            "a terminal monitor failure acknowledges completion without granting remote input"
        );
        state.members.get_mut(&target).unwrap().node.monitor_error = None;
        for member in state
            .members
            .values()
            .filter(|member| member.node.key != source)
        {
            let receiver = desired(&state, &member.node.key, &[], true).unwrap();
            let spec = &receiver["input"];
            assert_eq!(spec.peer, source);
            assert_eq!(spec.args[2], "receiver");
            assert_eq!(spec.args[3], "[::]:45876");
            assert!(!spec.activate && !spec.desired_remote);
        }
        state.activation += 1;
        let next = desired(&state, &source, &[], true).unwrap();
        assert!(!next["input"].activate);
        assert!(equivalent(&ready["input"], &next["input"]));
    }
}

#[test]
fn mixer_and_input_toggles_preserve_unrelated_streams_but_device_changes_restart_them() {
    let mut state = crate::group::model::tests::fixture(4);
    state.settings.microphone_enabled = true;
    state.bind_microphone();
    let output = state.plan().audio.unwrap();
    let before = desired(&state, &output, &[], true).unwrap();
    state.settings.keyboard_enabled = false;
    state.settings.mouse_enabled = false;
    state.settings.edge = true;
    for member in state.members.values_mut() {
        member.preferences.audio = AudioLevel {
            volume: 27,
            muted: true,
        };
    }
    state.settings.microphone_level.volume = 43;
    state.members.get_mut(&output).unwrap().preferences.output = Some(AudioLevel {
        volume: 81,
        muted: false,
    });
    let after = desired(&state, &output, &[], false).unwrap();
    for (name, spec) in &before {
        if spec.kind != Kind::Input {
            assert!(
                equivalent(spec, &after[name]),
                "input sharing restarted {name}"
            );
        }
    }
    state
        .members
        .get_mut(&output)
        .unwrap()
        .preferences
        .devices
        .speaker = Some("replacement-headphones".into());
    state
        .members
        .get_mut(&output)
        .unwrap()
        .node
        .devices
        .speakers
        .push(crate::audio::AudioDevice {
            id: "replacement-headphones".into(),
            name: "Replacement headphones".into(),
            default: false,
        });
    let changed = desired(&state, &output, &[], false).unwrap();
    for (name, spec) in &after {
        if spec.kind == Kind::AudioReceive {
            assert!(
                !equivalent(spec, &changed[name]),
                "output device was ignored for {name}"
            );
        }
    }
}

#[test]
fn four_computers_generate_real_worker_arguments_for_audio_and_microphone_fanout() {
    let mut state = crate::group::model::tests::fixture(4);
    state.settings.microphone_enabled = true;
    state.bind_microphone();
    let plan = state.plan();
    let output = plan.audio.unwrap();
    let microphone = plan.microphone.unwrap().computer;
    let listeners = desired(&state, &output, &[], true).unwrap();
    assert_eq!(
        listeners
            .values()
            .filter(|spec| spec.kind == Kind::AudioReceive)
            .count(),
        3
    );
    let senders = desired(&state, &microphone, &[], true).unwrap();
    assert_eq!(
        senders
            .values()
            .filter(|spec| spec.kind == Kind::MicrophoneSend)
            .count(),
        3
    );
    let ports = senders
        .values()
        .filter(|spec| spec.kind == Kind::MicrophoneSend)
        .map(|spec| spec.args[2].clone())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(ports.len(), 3);
    for member in state
        .members
        .values()
        .filter(|member| member.node.key != microphone)
    {
        let receiver = desired(&state, &member.node.key, &[], true).unwrap();
        let spec = &receiver["microphone-receive"];
        let port = spec.args[2].parse::<SocketAddr>().unwrap().port();
        assert!(ports.contains(&format!("[::]:{port}")));
    }
}
