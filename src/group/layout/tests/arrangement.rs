//! Placement, snapping, validation, and pixel geometry.

use super::super::geometry::{at, right};
use super::super::{
    LIMIT, Layout, Point, SHARED, Size, configured_shared, draft, move_component, routes_for,
    scene, validate,
};
use super::{display, fixture};
use crate::edge::ScreenRect;

#[test]
fn drafts_prune_old_components_unknown_geometry_does_not_block_known_peers_and_settings_preserve_layout()
 {
    let (mut state, keys) = fixture(3);
    state
        .members
        .get_mut(&keys[2])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native = None;
    validate(&state, &state.layout).unwrap();
    let saved = state.layout.clone();
    let mut settings = state.settings.clone();
    settings.audio_enabled = false;
    state.set_settings(state.revision, settings).unwrap();
    assert_eq!(state.layout, saved);
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .monitor
        .enabled = true;
    state.members.get_mut(&keys[0]).unwrap().node.monitor.id = "screen-0".into();
    state.members.get_mut(&keys[0]).unwrap().node.monitor.input = None;
    assert!(
        !configured_shared(&state, &keys[0]),
        "Auto-selected monitor metadata is not a shared declaration"
    );
    state.members.get_mut(&keys[0]).unwrap().node.monitor.input = Some(15);
    let changed = draft(&state);
    assert!(changed.positions.contains_key(SHARED) && !changed.positions.contains_key(&keys[0]));
    validate(&state, &changed).unwrap();
    state.set_layout(state.layout.revision, changed).unwrap();
    assert!(state.monitor_command.is_none());
}

#[test]
fn component_moves_keep_native_offsets_and_overlap_disables_only_affected_routes() {
    let (mut state, keys) = fixture(5);
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .devices
        .displays
        .push(display(
            "second",
            ScreenRect {
                x: -100,
                y: 0,
                width: 100,
                height: 100,
            },
            10,
        ));
    let before = scene(&state, &state.layout);
    let moved = move_component(&state, &state.layout, &keys[0], Point { x: 50, y: 300 }, 0);
    let after = scene(&state, &moved);
    let original = before
        .surfaces
        .iter()
        .filter(|surface| surface.computer.as_ref() == Some(&keys[0]))
        .filter_map(|surface| surface.rect)
        .collect::<Vec<_>>();
    let translated = after
        .surfaces
        .iter()
        .filter(|surface| surface.computer.as_ref() == Some(&keys[0]))
        .filter_map(|surface| surface.rect)
        .collect::<Vec<_>>();
    assert_eq!(
        original[0].x - original[1].x,
        translated[0].x - translated[1].x
    );
    state
        .layout
        .positions
        .insert(keys[2].clone(), Point { x: 100, y: 0 });
    state
        .layout
        .positions
        .insert(keys[3].clone(), Point { x: 400, y: 0 });
    state
        .layout
        .positions
        .insert(keys[4].clone(), Point { x: 500, y: 0 });
    assert!(validate(&state, &state.layout).is_err());
    assert!(routes_for(&state, &keys[0]).boundaries.is_empty());
    assert!(!routes_for(&state, &keys[3]).boundaries.is_empty());
    state.validate().unwrap();
}

#[test]
fn fresh_wide_display_components_do_not_overlap_and_existing_origins_stay_put() {
    let (mut state, keys) = fixture(3);
    state.layout = Layout::default();
    for member in state.members.values_mut() {
        let native = member.node.devices.displays[0].native.as_mut().unwrap();
        native.rect.width = 3840;
        native.rect.height = 2160;
    }
    let proposed = draft(&state);
    assert!(scene(&state, &proposed).problems.is_empty());
    validate(&state, &proposed).unwrap();
    state.layout = proposed.clone();
    state
        .layout
        .positions
        .insert(keys[0].clone(), Point { x: -4000, y: 300 });
    assert_eq!(
        draft(&state).positions[&keys[0]],
        Point { x: -4000, y: 300 }
    );
}

#[test]
fn fractional_component_scale_preserves_touching_edges_without_one_pixel_overlap() {
    let anchor = ScreenRect {
        x: 0,
        y: 0,
        width: 200,
        height: 200,
    };
    let size = Some(Size {
        width: 100,
        height: 100,
    });
    let first = at(
        ScreenRect {
            x: 201,
            y: 0,
            width: 101,
            height: 100,
        },
        anchor,
        Point::default(),
        size,
    )
    .unwrap();
    let second = at(
        ScreenRect {
            x: 302,
            y: 0,
            width: 101,
            height: 100,
        },
        anchor,
        Point::default(),
        size,
    )
    .unwrap();
    assert_eq!(right(first), i64::from(second.x));
}

#[test]
fn known_component_far_edges_must_fit_while_unavailable_geometry_stays_permissive() {
    let (mut state, keys) = fixture(3);
    state
        .members
        .get_mut(&keys[2])
        .unwrap()
        .node
        .devices
        .displays[0]
        .native = None;
    state
        .layout
        .positions
        .insert(keys[2].clone(), Point { x: LIMIT, y: 0 });
    validate(&state, &state.layout).unwrap();
    state.layout.positions.insert(
        keys[1].clone(),
        Point {
            x: LIMIT - 10,
            y: 0,
        },
    );
    assert!(
        validate(&state, &state.layout)
            .unwrap_err()
            .to_string()
            .ends_with("out of range")
    );
}
