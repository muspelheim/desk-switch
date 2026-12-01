//! Routing decisions, cache invalidation, and exact native boundaries.

use super::super::{DisplayTarget, Point, RoutingCache, resolve_crossing, routes_for, scene};
use super::super::{geometry::touching_segment as native_segment, scene::id};
use super::{crossing, fixture};
use crate::edge::{Crossing, ScreenRect, Side};
use std::collections::BTreeSet;

#[test]
fn partial_neighbor_maps_to_the_exact_destination_screen_and_ordinary_activation_never_selects_ddc()
{
    let (mut state, keys) = fixture(2);
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native
        .as_mut()
        .unwrap()
        .rect
        .height = 200;
    state
        .members
        .get_mut(&keys[1])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native
        .as_mut()
        .unwrap()
        .rect
        .x = 500;
    state
        .layout
        .positions
        .insert(keys[1].clone(), Point { x: 100, y: 100 });
    let event = crossing(&state, &keys[0], Side::Right, 49151);
    let activation = resolve_crossing(&state, &keys[0], event).unwrap().unwrap();
    assert_eq!(activation.entry.screen.x, 500);
    assert_eq!(activation.entry.side, Side::Left);
    assert!(activation.entry.position.abs_diff(u16::MAX / 2) < 1000);
    assert!(
        resolve_crossing(
            &state,
            &keys[0],
            Crossing {
                position: 1000,
                ..event
            }
        )
        .is_err()
    );
    let target = activation.target.clone();
    let entry = activation.entry;
    state
        .activate_display(&keys[0], target.clone(), Some(entry))
        .unwrap();
    assert!(state.monitor_command.is_none() && state.confirmed_monitor.is_none());
    let previous = state.activation;
    state
        .activate_display(&keys[0], target, Some(entry))
        .unwrap();
    assert_eq!(
        state.activation,
        previous + 1,
        "An explicit display entry can retry a failed native reposition"
    );
    assert!(state.monitor_command.is_none());
    assert!(resolve_crossing(&state, &keys[0], event).unwrap().is_none());
}

#[test]
fn four_sides_use_positive_edge_intervals_without_corner_neighbors_and_stale_routes_fail_closed() {
    let (mut state, keys) = fixture(6);
    for (key, point) in keys.iter().zip([
        Point { x: 0, y: 0 },
        Point { x: -100, y: 0 },
        Point { x: 100, y: 0 },
        Point { x: 0, y: -100 },
        Point { x: 0, y: 100 },
        Point { x: 100, y: 100 },
    ]) {
        state.layout.positions.insert(key.clone(), point);
    }
    let routes = routes_for(&state, &keys[0]);
    assert_eq!(
        routes
            .boundaries
            .iter()
            .map(|boundary| boundary.side)
            .collect::<BTreeSet<_>>()
            .len(),
        4
    );
    assert!(
        !scene(&state, &state.layout)
            .contacts
            .iter()
            .any(|contact| contact.from == id(&keys[0], "screen-0")
                && contact.to == id(&keys[5], "screen-5"))
    );
    let event = crossing(&state, &keys[0], Side::Right, 32767);
    assert!(resolve_crossing(&state, &keys[1], event).is_err());
    state
        .members
        .get_mut(&keys[2])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native
        .as_mut()
        .unwrap()
        .epoch += 1;
    assert!(resolve_crossing(&state, &keys[0], event).unwrap().is_none());
    state.members.get_mut(&keys[2]).unwrap().online = false;
    assert!(
        !routes_for(&state, &keys[0])
            .boundaries
            .iter()
            .any(|boundary| boundary.side == Side::Right)
    );
}

#[test]
fn offline_active_display_returns_input_without_leaving_inconsistent_focus_fields() {
    let (mut state, keys) = fixture(2);
    state
        .activate_display(
            &keys[0],
            DisplayTarget::Ordinary {
                computer: keys[1].clone(),
                display: "screen-1".into(),
            },
            None,
        )
        .unwrap();
    state.members.get_mut(&keys[1]).unwrap().online = false;
    state.reconcile_input();
    assert_eq!(state.active_input.as_ref(), Some(&keys[0]));
    assert!(
        state.active_display.is_none()
            && state.display_entry.is_none()
            && state.active_input_entry.is_none()
    );
    state.validate().unwrap();
}

#[test]
fn routing_cache_ignores_unrelated_updates_and_activation_only_refreshes_the_header() {
    let (mut state, keys) = fixture(2);
    let mut cache = RoutingCache::default();
    let original = cache.routes_for(&state, &keys[0]);
    assert_eq!(cache.builds, 1);
    state.revision += 1;
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .preferences
        .audio
        .volume = 37;
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .diagnostics
        .line("Audio", "Continuity updated");
    assert_eq!(cache.routes_for(&state, &keys[0]), original);
    state.activation += 1;
    let changed = cache.routes_for(&state, &keys[0]);
    assert_eq!(cache.builds, 1);
    assert_eq!(changed.activation, state.activation);
    assert_eq!(changed.boundaries, original.boundaries);
    state
        .members
        .get_mut(&keys[1])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native
        .as_mut()
        .unwrap()
        .epoch += 1;
    cache.routes_for(&state, &keys[0]);
    assert_eq!(cache.builds, 2);
    state.settings.edge = false;
    assert!(cache.routes_for(&state, &keys[0]).boundaries.is_empty());
    assert_eq!(cache.builds, 2);
}

#[test]
fn protection_changes_invalidate_cached_and_queued_edges_without_losing_native_barriers() {
    let (mut state, keys) = fixture(2);
    let mut cache = RoutingCache::default();
    let original = cache.routes_for(&state, &keys[0]);
    let queued = crossing(&state, &keys[0], Side::Right, 32767);
    state.settings.edge_delay_ms = 300;
    state.revision += 1;
    state.edge_policy_revision = state.revision;
    let delayed = cache.routes_for(&state, &keys[0]);
    assert_ne!(delayed.revision, original.revision);
    assert_eq!(delayed.policy.dwell_ms, 300);
    assert!(
        resolve_crossing(&state, &keys[0], queued)
            .unwrap()
            .is_none()
    );
    state.settings.edge_protect_corners = false;
    state.revision += 1;
    state.edge_policy_revision = state.revision;
    let corners = cache.routes_for(&state, &keys[0]);
    assert_ne!(corners.revision, delayed.revision);
    assert!(!corners.policy.protect_corners);
    let before_pause = crossing(&state, &keys[0], Side::Right, 32767);
    state.edge_paused = true;
    state.revision += 1;
    state.edge_policy_revision = state.revision;
    let paused = cache.routes_for(&state, &keys[0]);
    assert_ne!(paused.revision, corners.revision);
    assert!(paused.policy.paused);
    assert_eq!(paused.boundaries, corners.boundaries);
    assert!(
        resolve_crossing(&state, &keys[0], before_pause)
            .unwrap()
            .is_none()
    );
    assert_eq!(cache.builds, 4);
    state.edge_paused = false;
    state.revision += 1;
    state.edge_policy_revision = state.revision;
    let resumed = cache.routes_for(&state, &keys[0]);
    assert_eq!(resumed.policy, corners.policy);
    assert_eq!(resumed.boundaries, corners.boundaries);
    assert_ne!(resumed.revision, corners.revision);
    assert!(
        resolve_crossing(&state, &keys[0], before_pause)
            .unwrap()
            .is_none()
    );
    assert_eq!(cache.builds, 5);
}

#[test]
fn a_partial_neighbor_ending_at_the_last_source_pixel_excludes_that_pixel() {
    let (mut state, keys) = fixture(2);
    state
        .members
        .get_mut(&keys[1])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native
        .as_mut()
        .unwrap()
        .rect
        .height = 99;
    let routes = routes_for(&state, &keys[0]);
    let boundary = routes
        .boundaries
        .iter()
        .find(|boundary| boundary.side == Side::Right)
        .unwrap();
    assert!(!boundary.contains(u16::MAX));
    assert!(boundary.contains(u16::MAX / 2));
    let a = ScreenRect {
        x: 0,
        y: 0,
        width: 100,
        height: 100,
    };
    let b = ScreenRect {
        x: 100,
        y: 0,
        width: 100,
        height: 99,
    };
    assert_eq!(native_segment(a, b, Side::Right).unwrap().1, u16::MAX - 1);
}
