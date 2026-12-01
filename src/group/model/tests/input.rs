//! Input recovery and automatic ownership as computers reconnect.

use super::super::Workspace;
use super::{confirm_monitor, fixture, key};
use crate::workspace::{self, Selection};

#[test]
fn temporary_disconnect_restores_input_intent_without_repeating_monitor_commands() {
    let mut state = fixture(2);
    state.settings.monitor_enabled = true;
    let source = key(1);
    let target = key(2);
    state.activate(&source, &target, None).unwrap();
    confirm_monitor(&mut state, &source, None);
    let monitor = state.active_monitor.clone();
    let confirmed = state.confirmed_monitor.clone();
    let command = state.monitor_command.clone();
    let selected = state.activation;
    state.members.get_mut(&target).unwrap().online = false;
    state.reconcile_input();
    assert_eq!(state.active_input.as_ref(), Some(&source));
    assert_eq!(state.input_intent.as_ref(), Some(&target));
    assert!(state.activation > selected);
    assert_eq!(state.members[&source].input_ready, state.activation);
    assert_eq!(state.monitor_command, command);

    // The intention survives a restart while the destination is offline.
    let mut restored: Workspace =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    let fallback = restored.activation;
    restored.members.get_mut(&target).unwrap().online = true;
    restored.reconcile_input();
    assert_eq!(restored.active_input.as_ref(), Some(&target));
    assert_eq!(restored.input_intent.as_ref(), Some(&target));
    assert!(restored.activation > fallback);
    assert_eq!(restored.members[&target].input_ready, restored.activation);
    assert_eq!(restored.active_monitor, monitor);
    assert_eq!(restored.confirmed_monitor, confirmed);
    assert_eq!(restored.monitor_command, command);
    restored.validate().unwrap();

    state.return_input().unwrap();
    state.members.get_mut(&target).unwrap().online = true;
    state.reconcile_input();
    assert_eq!(state.active_input.as_ref(), Some(&source));
    assert_eq!(state.input_intent.as_ref(), Some(&source));
    assert_eq!(state.monitor_command, command);
    assert_eq!(state.active_monitor, monitor);
    state.validate().unwrap();
}

#[test]
fn recovery_intent_cannot_bypass_pending_or_failed_monitor_selection() {
    let mut state = fixture(2);
    state.settings.monitor_enabled = true;
    let source = key(1);
    let target = key(2);
    state.activate(&source, &target, None).unwrap();
    let pending = state.clone();
    state.members.get_mut(&target).unwrap().online = false;
    state.reconcile_input();
    assert_eq!(state.activation, pending.activation);
    assert_eq!(state.active_input, pending.active_input);
    assert_eq!(state.monitor_command, pending.monitor_command);
    state
        .monitor_result(&source, state.activation, Some("DDCRC_RETRIES(EIO)".into()))
        .unwrap();
    state.reconcile_input();
    assert_eq!(state.active_input.as_ref(), Some(&source));
    let fallback = state.clone();
    state.members.get_mut(&target).unwrap().online = true;
    state.reconcile_input();
    assert_eq!(state.active_input.as_ref(), Some(&source));
    assert_eq!(state.input_intent.as_ref(), Some(&target));
    assert_eq!(state.activation, fallback.activation);
    assert_eq!(state.monitor_command, fallback.monitor_command);
    state.validate().unwrap();
}

#[test]
fn physical_input_hotplug_moves_auto_owner_without_changing_the_monitor_or_manual_choice() {
    let mut state = fixture(2);
    let windows = key(1);
    let ubuntu = key(2);
    state.active_input = Some(ubuntu.clone());
    state.active_monitor = Some(ubuntu.clone());
    let monitor = state.active_monitor.clone();
    let activation = state.activation;
    assert_eq!(state.plan().input, Some(windows.clone()));

    let mut unplugged = state.members[&windows].node.clone();
    let keyboards = std::mem::take(&mut unplugged.devices.keyboards);
    let mice = std::mem::take(&mut unplugged.devices.mice);
    unplugged.hardware = workspace::hardware::hardware(
        &unplugged.devices,
        &state.members[&windows].preferences.devices,
        true,
    );
    state.update_node(&windows, unplugged, None, 0).unwrap();
    state.reconcile_input();
    assert!(state.plan().input.is_none());
    assert!(state.routes(&windows).input_targets.is_empty());
    assert!(state.routes(&ubuntu).input_source.is_none());

    let mut attached = state.members[&ubuntu].node.clone();
    attached.devices.keyboards = keyboards;
    attached.devices.mice = mice;
    attached.hardware = workspace::hardware::hardware(
        &attached.devices,
        &state.members[&ubuntu].preferences.devices,
        true,
    );
    state.update_node(&ubuntu, attached, None, 0).unwrap();
    state.reconcile_input();
    assert_eq!(state.plan().input, Some(ubuntu.clone()));
    assert_eq!(state.routes(&windows).input_source.unwrap().key, ubuntu);
    assert_eq!(state.routes(&ubuntu).input_targets[0].key, windows);
    assert_eq!(state.active_input.as_ref(), Some(&ubuntu));
    assert_eq!(state.active_monitor, monitor);
    assert_eq!(state.activation, activation);
    assert!(state.monitor_command.is_none());
    state.validate().unwrap();

    state.settings.input = Selection::Computer(windows.clone());
    state.reconcile_input();
    assert!(state.plan().input.is_none());
    assert_eq!(state.settings.input, Selection::Computer(windows));
}
