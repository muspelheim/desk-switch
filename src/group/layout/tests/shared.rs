//! Shared-monitor ownership and component behavior.

use super::super::{
    DisplayTarget, SHARED, configured_shared, draft, resolve_crossing, routes_for, scene,
    shared_binding,
};
use super::{crossing, shared_fixture};
use crate::edge::Side;

#[test]
fn one_shared_tile_uses_confirmed_owner_and_regular_participant_entry_preserves_physical_selection()
{
    let (mut state, keys) = shared_fixture();
    let scene = scene(&state, &state.layout);
    assert_eq!(
        scene
            .surfaces
            .iter()
            .filter(|surface| surface.shared)
            .count(),
        1
    );
    assert!(scene.problems.is_empty());
    assert!(
        !routes_for(&state, &keys[1])
            .boundaries
            .iter()
            .any(|boundary| boundary.side == Side::Left),
        "Same-PC ordinary edges remain native"
    );
    let event = crossing(&state, &keys[0], Side::Left, 32767);
    let activation = resolve_crossing(&state, &keys[0], event).unwrap().unwrap();
    assert_eq!(
        activation.target,
        DisplayTarget::Shared {
            computer: keys[1].clone()
        }
    );
    state
        .activate_display(&keys[0], activation.target, Some(activation.entry))
        .unwrap();
    assert!(state.monitor_command.is_none());
    let event = crossing(&state, &keys[1], Side::Right, 32767);
    let activation = resolve_crossing(&state, &keys[0], event).unwrap().unwrap();
    assert_eq!(
        activation.target,
        DisplayTarget::Ordinary {
            computer: keys[0].clone(),
            display: "private-0".into()
        }
    );
    state
        .activate_display(&keys[0], activation.target, Some(activation.entry))
        .unwrap();
    assert!(state.monitor_command.is_none());
    assert_eq!(state.confirmed_monitor.as_ref(), Some(&keys[1]));
    state.members.get_mut(&keys[1]).unwrap().online = false;
    assert!(
        routes_for(&state, &keys[0])
            .boundaries
            .iter()
            .any(|boundary| boundary.id == 0 && boundary.side == Side::Left)
    );
}

#[test]
fn configured_shared_membership_survives_an_inactive_binding_disappearing_without_reflow() {
    let (mut state, keys) = shared_fixture();
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .devices
        .displays
        .retain(|display| display.id != "screen-0");
    assert!(configured_shared(&state, &keys[0]));
    assert!(shared_binding(&state, &keys[0]).is_none());
    let changed = scene(&state, &state.layout);
    assert_eq!(
        changed
            .surfaces
            .iter()
            .filter(|surface| surface.shared)
            .count(),
        1
    );
    let private = changed
        .surfaces
        .iter()
        .find(|surface| surface.label.contains("private-0"))
        .unwrap();
    assert_eq!(private.component, SHARED);
    assert!(private.rect.is_none() && !private.available);
    assert_eq!(draft(&state).positions, state.layout.positions);
}
