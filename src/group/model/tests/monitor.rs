//! Physical monitor switch generations, preparation, and completion.

use super::super::Workspace;
use super::{confirm_monitor, fixture, key};

#[test]
fn dp_to_hdmi_waits_for_the_destination_signal_and_accepts_only_its_acknowledgement() {
    let mut state = fixture(2);
    state.settings.monitor_enabled = true;
    state.members.get_mut(&key(1)).unwrap().node.monitor.input = Some(0x0f);
    state.members.get_mut(&key(2)).unwrap().node.monitor.input = Some(0x11);
    state.confirmed_monitor = Some(key(1));
    state.activate(&key(1), &key(2), None).unwrap();
    let command = state.monitor_command.as_ref().unwrap().clone();
    assert_eq!(
        (command.writer.as_str(), command.input),
        (key(1).as_str(), 0x11)
    );
    assert!(!command.prepared);
    assert!(state.monitor_result(&key(1), command.id, None).is_err());
    assert!(state.monitor_prepared(&key(1), command.id, None).is_err());
    assert!(
        state
            .monitor_prepared(&key(2), command.id + 1, None)
            .is_err()
    );
    assert_eq!(state.monitor_command.as_ref(), Some(&command));
    state.monitor_prepared(&key(2), command.id, None).unwrap();
    assert!(state.monitor_command.as_ref().unwrap().prepared);
    assert!(state.switch_pending());
    state.monitor_result(&key(1), command.id, None).unwrap();
    assert_eq!(state.confirmed_monitor, Some(key(2)));
    state.validate().unwrap();
}

#[test]
fn unavailable_destination_finishes_without_permission_to_write_or_losing_the_visible_input() {
    let mut state = fixture(2);
    state.settings.monitor_enabled = true;
    state.confirmed_monitor = Some(key(1));
    state.activate(&key(1), &key(2), None).unwrap();
    let id = state.activation;
    state
        .monitor_prepared(&key(2), id, Some("HDMI output is disabled".into()))
        .unwrap();
    let command = state.monitor_command.as_ref().unwrap();
    assert!(!command.prepared);
    assert!(command.result.as_ref().unwrap().error.is_some());
    assert!(!state.switch_pending());
    assert_eq!(state.confirmed_monitor, Some(key(1)));
    assert_eq!(state.active_input, Some(key(1)));
    assert_eq!(state.members[&key(1)].input_ready, id);
    assert!(state.monitor_result(&key(1), id, None).is_err());
    state.monitor_prepared(&key(2), id, None).unwrap();
    assert!(!state.monitor_command.as_ref().unwrap().prepared);
    state.validate().unwrap();
}

#[test]
fn failed_switches_preserve_input_monitor_entry_and_counters() {
    for position in [None, Some(12_345)] {
        let mut state = fixture(3);
        state.settings.monitor_enabled = true;
        state.active_input = Some(key(1));
        state.active_monitor = Some(key(1));
        state.active_input_entry = Some(999);
        let original = state.clone();
        assert!(state.activate(&key(1), &key(4), position).is_err());
        assert_eq!(state, original);

        state.members.get_mut(&key(2)).unwrap().node.monitor.input = Some(15);
        let original = state.clone();
        assert!(state.activate(&key(1), &key(2), position).is_err());
        assert_eq!(state, original);

        state.members.get_mut(&key(2)).unwrap().node.monitor.input = Some(16);
        state.revision = u64::MAX - 1;
        let original = state.clone();
        assert!(state.activate(&key(1), &key(2), position).is_err());
        assert_eq!(state, original);

        state.revision = 0;
        state.activation = u64::MAX;
        state.members.get_mut(&key(1)).unwrap().input_ready = u64::MAX;
        let original = state.clone();
        assert!(state.activate(&key(1), &key(2), position).is_err());
        assert_eq!(state, original);
    }
}

#[test]
fn switches_wait_for_terminal_monitor_ack_and_allow_one_explicit_retry() {
    let mut state = fixture(3);
    state.settings.monitor_enabled = true;
    state.activate(&key(1), &key(2), Some(12_345)).unwrap();
    assert!(state.switch_pending());
    let pending = state.clone();
    let mut disabled = state.settings.clone();
    disabled.monitor_enabled = false;
    assert!(state.set_settings(state.revision, disabled).is_err());
    assert_eq!(
        state, pending,
        "Disabling video cannot bypass an in-flight monitor command"
    );
    assert!(state.activate(&key(1), &key(3), None).is_err());
    assert!(state.activate(&key(1), &key(2), Some(12_345)).is_err());
    assert_eq!(state, pending);

    let mut node = state.members[&key(2)].node.clone();
    node.monitor_error = Some("A failure from an earlier attempt".into());
    state.update_node(&key(2), node.clone(), None, 0).unwrap();
    assert!(state.switch_pending());
    assert!(state.members[&key(2)].node.monitor_error.is_none());
    state.update_node(&key(2), node, None, 1).unwrap();
    assert!(
        state.switch_pending(),
        "A target snapshot cannot acknowledge the writer's command"
    );
    assert!(state.monitor_result(&key(2), 1, None).is_err());
    state
        .monitor_result(&key(1), 1, Some("/dev/i2c-5: EIO".into()))
        .unwrap();
    assert!(!state.switch_pending());
    assert!(state.confirmed_monitor.is_none());
    state.activate(&key(1), &key(2), Some(12_345)).unwrap();
    assert_eq!(state.monitor_command.as_ref().unwrap().writer, key(1));
    assert_eq!(state.activation, 2);
    assert!(state.switch_pending());
    assert!(state.members[&key(2)].node.monitor_error.is_none());
    assert!(state.activate(&key(1), &key(2), Some(12_345)).is_err());

    let mut node = state.members[&key(2)].node.clone();
    node.input_error = Some("Native input is still reconnecting".into());
    state.update_node(&key(2), node, None, 2).unwrap();
    assert!(state.switch_pending());
    confirm_monitor(&mut state, &key(1), Some(2));
    assert!(
        !state.switch_pending(),
        "Input authentication must not hold the monitor gate"
    );
    let completed = state.clone();
    state.activate(&key(1), &key(2), Some(12_345)).unwrap();
    assert!(state.monitor_command.is_none());
    assert_eq!(state.confirmed_monitor, completed.confirmed_monitor);
    assert_eq!(state.activation, completed.activation + 1);
    assert_eq!(state.input_request, state.activation);

    state.activate(&key(1), &key(3), None).unwrap();
    assert_eq!(
        state.monitor_command.as_ref().unwrap().writer,
        key(2),
        "The visible PC writes, independently of keyboard ownership"
    );
    assert!(state.switch_pending());
    state.members.get_mut(&key(3)).unwrap().online = false;
    assert!(
        state.switch_pending(),
        "Offline status cannot permit overlapping physical commands"
    );
    state.monitor_command.as_mut().unwrap().deadline_ms = 1;
    state.expire_monitor();
    assert!(state.switch_pending());
    assert!(state.activate(&key(1), &key(1), None).is_err());
    confirm_monitor(&mut state, &key(2), None);
    assert!(!state.switch_pending());
    assert!(state.confirmed_monitor.is_none());
    state.activate(&key(1), &key(1), None).unwrap();
    let before = state.clone();
    let node = state.members[&key(1)].node.clone();
    assert!(
        state
            .update_node(&key(1), node, None, state.activation + 1)
            .is_err()
    );
    assert_eq!(state, before);
}

#[test]
fn failed_input_returns_preserve_the_monitor_and_cannot_bypass_an_inflight_switch() {
    let mut state = fixture(3);
    state.settings.monitor_enabled = true;
    state.activate(&key(1), &key(2), Some(123)).unwrap();
    let pending = state.clone();
    assert!(state.return_input().is_err());
    assert_eq!(state, pending);
    let node = state.members[&key(2)].node.clone();
    state
        .update_node(&key(2), node, None, state.activation)
        .unwrap();
    assert!(state.switch_pending());
    confirm_monitor(&mut state, &key(1), None);
    let monitor = state.active_monitor.clone();
    state.return_input().unwrap();
    assert_eq!(state.active_input, Some(key(1)));
    assert_eq!(state.active_monitor, monitor);
    assert_eq!(state.active_input_entry, None);
    assert_eq!(state.activation, 2);
    assert_eq!(state.members[&key(1)].input_ready, state.activation);
    assert!(!state.switch_pending());
    let returned = state.clone();
    state.return_input().unwrap();
    assert_eq!(state.active_input, returned.active_input);
    assert_eq!(state.active_monitor, returned.active_monitor);
    assert_eq!(state.monitor_command, returned.monitor_command);
    assert_eq!(state.input_request, returned.input_request + 1);
}

#[test]
fn delayed_monitor_results_cannot_modify_later_generations() {
    let mut state = fixture(3);
    state.settings.monitor_enabled = true;
    state.activate(&key(1), &key(2), None).unwrap();
    confirm_monitor(&mut state, &key(1), Some(1));
    state.return_input().unwrap();
    let returned = state.clone();
    confirm_monitor(&mut state, &key(1), Some(1));
    assert_eq!(state, returned);
    state.activate(&key(1), &key(3), None).unwrap();
    let pending = state.clone();
    confirm_monitor(&mut state, &key(1), Some(1));
    assert_eq!(state, pending);
    assert!(
        state
            .monitor_result(&key(1), 1, Some("bad\0error".into()))
            .is_err()
    );
    assert!(state.monitor_result(&key(1), 3, None).is_err());
    assert!(state.monitor_result(&key(2), 4, None).is_err());
    assert_eq!(state, pending);
    state
        .monitor_result(&key(2), 3, Some("I/O error after issuance".into()))
        .unwrap();
    let failed = state.clone();
    confirm_monitor(&mut state, &key(1), Some(1));
    assert_eq!(state, failed);
}

#[test]
fn legacy_failed_destination_is_not_treated_as_a_confirmed_writer() {
    let mut previous = fixture(3);
    previous.settings.monitor_enabled = true;
    previous.active_input = Some(key(2));
    previous.active_monitor = Some(key(2));
    previous.activation = 7;
    previous.members.get_mut(&key(2)).unwrap().input_ready = 7;
    previous
        .members
        .get_mut(&key(2))
        .unwrap()
        .node
        .monitor_error = Some("DDCRC_RETRIES(EIO)".into());
    let mut json = serde_json::to_value(previous).unwrap();
    json.as_object_mut().unwrap().remove("confirmed_monitor");
    json.as_object_mut().unwrap().remove("monitor_command");
    let mut state: Workspace = serde_json::from_value(json).unwrap();
    state.validate().unwrap();
    assert!(state.monitor_command.is_none() && state.confirmed_monitor.is_none());
    state.activate(&key(1), &key(2), None).unwrap();
    let command = state.monitor_command.as_ref().unwrap();
    assert_eq!(command.writer, key(1));
    assert_eq!(command.destination, key(2));
    assert_eq!(command.input, 16);
    assert_eq!(state.members[&key(2)].input_ready, 0);
    assert!(state.switch_pending());
}

#[test]
fn explicit_pc_selection_can_retry_a_stale_confirmation_once_per_click() {
    let mut state = fixture(2);
    state.settings.monitor_enabled = true;
    let source = key(1);
    let target = key(2);
    state.activate(&source, &target, None).unwrap();
    confirm_monitor(&mut state, &source, None);
    state.return_input().unwrap();
    assert_eq!(state.active_input.as_ref(), Some(&source));
    assert_eq!(state.confirmed_monitor.as_ref(), Some(&target));

    state.activate(&source, &target, None).unwrap();
    let command = state.monitor_command.clone().unwrap();
    assert_eq!(command.destination, target);
    assert_eq!(command.writer, target);
    assert_eq!(command.input, 16);
    assert!(state.switch_pending());
    assert_eq!(state.members[&target].input_ready, 0);
    let pending = state.clone();
    assert!(state.activate(&source, &target, None).is_err());
    assert_eq!(state, pending);
    confirm_monitor(&mut state, &target, Some(command.id));
    assert_eq!(state.members[&target].input_ready, state.activation);
    let completed = state.activation;
    state.activate(&source, &target, None).unwrap();
    let retry = state.monitor_command.clone().unwrap();
    assert_eq!(retry.id, completed + 1);
    assert_eq!(retry.writer, source);
    assert_eq!(retry.destination, target);
    assert_eq!(retry.input, 16);
    assert!(!retry.prepared);
    assert_eq!(state.input_request, completed + 1);
    let pending = state.clone();
    assert!(state.activate(&source, &target, None).is_err());
    assert_eq!(state, pending);
    confirm_monitor(&mut state, &source, Some(retry.id));
    assert!(!state.switch_pending());
    state.validate().unwrap();
}

#[test]
fn different_app_versions_with_matching_protocols_can_request_dp_to_hdmi() {
    let mut state = fixture(2);
    let source = key(1);
    let target = key(2);
    state.settings.monitor_enabled = true;
    state
        .members
        .get_mut(&source)
        .unwrap()
        .node
        .version
        .as_mut()
        .unwrap()
        .app = "0.11.0".into();
    state
        .members
        .get_mut(&target)
        .unwrap()
        .node
        .version
        .as_mut()
        .unwrap()
        .app = "0.11.3".into();
    state.members.get_mut(&source).unwrap().node.monitor.input = Some(0x0f);
    state.members.get_mut(&target).unwrap().node.monitor.input = Some(0x11);
    state.confirmed_monitor = Some(source.clone());
    state.activate(&source, &target, None).unwrap();
    let command = state.monitor_command.clone().unwrap();
    assert_eq!(command.writer, source);
    assert_eq!(command.input, 0x11);
    assert!(state.monitor_result(&source, command.id, None).is_err());
    state.monitor_prepared(&target, command.id, None).unwrap();
    state.monitor_result(&source, command.id, None).unwrap();
    assert_eq!(state.confirmed_monitor, Some(target));
    assert!(!state.switch_pending());
}

#[test]
fn monitor_binding_changes_invalidate_confirmation_but_cosmetic_updates_do_not() {
    let mut original = fixture(2);
    original.confirmed_monitor = Some(key(2));
    let mut cosmetic = original.members[&key(1)].node.clone();
    cosmetic.monitor.name = "A clearer monitor name".into();
    original.update_node(&key(1), cosmetic, None, 0).unwrap();
    assert_eq!(original.confirmed_monitor, Some(key(2)));
    for changed in 0..3 {
        let mut state = original.clone();
        let mut node = state.members[&key(1)].node.clone();
        match changed {
            0 => node.monitor.id = "another-connector".into(),
            1 => node.monitor.input = Some(99),
            _ => node.monitor.enabled = false,
        }
        state.update_node(&key(1), node, None, 0).unwrap();
        assert!(state.confirmed_monitor.is_none());
        assert!(state.monitor_command.is_none());
    }
}

#[test]
fn monitor_requires_a_unique_saved_input_and_settings_cannot_strand_borrowed_input() {
    let mut workspace = fixture(3);
    workspace.settings.monitor_enabled = true;
    assert_eq!(workspace.monitor_input(&key(3)).unwrap(), 17);
    workspace
        .members
        .get_mut(&key(2))
        .unwrap()
        .node
        .monitor
        .input = Some(17);
    assert!(workspace.monitor_input(&key(3)).is_err());
    workspace.active_input = Some(key(3));
    let original = workspace.settings.clone();
    let mut settings = original.clone();
    settings.keyboard_enabled = false;
    assert!(workspace.set_settings(0, settings).is_err());
    assert_eq!(workspace.settings, original);
    workspace
        .members
        .get_mut(&key(1))
        .unwrap()
        .preferences
        .devices
        .keyboard = Some("missing".into());
    assert!(workspace.plan().input.is_none());
}
