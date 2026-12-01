//! Shared fixtures for layout and input-edge routing tests.

#[path = "tests/arrangement.rs"]
mod arrangement;
#[path = "tests/routing.rs"]
mod routing;
#[path = "tests/shared.rs"]
mod shared;

use super::{super::model::Workspace, Layout, Point, SHARED, Size, routes_for};
use crate::{
    edge::{Crossing, NativeScreen, ScreenRect, Side},
    workspace::devices::Display,
};
use std::collections::BTreeMap;

fn display(id: &str, rect: ScreenRect, epoch: u64) -> Display {
    Display {
        id: id.into(),
        name: id.into(),
        fingerprint: String::new(),
        native: Some(NativeScreen {
            native_id: id.into(),
            rect,
            epoch,
        }),
    }
}
fn fixture(count: usize) -> (Workspace, Vec<String>) {
    let mut state = super::super::model::tests::fixture(count);
    let keys = state.members.keys().cloned().collect::<Vec<_>>();
    for (index, key) in keys.iter().enumerate() {
        let member = state.members.get_mut(key).unwrap();
        member.node.monitor.enabled = false;
        member.node.devices.displays = vec![display(
            &format!("screen-{index}"),
            ScreenRect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            index as u64 + 1,
        )];
    }
    state.settings.edge = true;
    state.active_input = Some(keys[0].clone());
    state.activation = 1;
    state.layout = Layout {
        revision: 1,
        positions: keys
            .iter()
            .enumerate()
            .map(|(index, key)| {
                (
                    key.clone(),
                    Point {
                        x: index as i32 * 100,
                        y: 0,
                    },
                )
            })
            .collect(),
        shared_size: None,
    };
    (state, keys)
}
fn crossing(state: &Workspace, computer: &str, side: Side, position: u16) -> Crossing {
    let routes = routes_for(state, computer);
    let boundary = routes
        .boundaries
        .iter()
        .find(|boundary| boundary.id != 0 && boundary.side == side)
        .unwrap();
    Crossing {
        revision: routes.revision,
        activation: routes.activation,
        boundary: boundary.id,
        position,
    }
}

fn shared_fixture() -> (Workspace, Vec<String>) {
    let (mut state, keys) = fixture(3);
    for (index, key) in keys[..2].iter().enumerate() {
        let member = state.members.get_mut(key).unwrap();
        member.node.monitor.enabled = true;
        member.node.monitor.id = format!("screen-{index}");
        member.node.monitor.input = Some(15 + 2 * index as u16);
    }
    state
        .members
        .get_mut(&keys[0])
        .unwrap()
        .node
        .devices
        .displays
        .push(display(
            "private-0",
            ScreenRect {
                x: 100,
                y: 0,
                width: 100,
                height: 100,
            },
            10,
        ));
    state
        .members
        .get_mut(&keys[1])
        .unwrap()
        .node
        .devices
        .displays
        .push(display(
            "private-1",
            ScreenRect {
                x: -100,
                y: 0,
                width: 100,
                height: 100,
            },
            11,
        ));
    state.confirmed_monitor = Some(keys[1].clone());
    state.active_monitor = Some(keys[1].clone());
    state.layout = Layout {
        revision: 1,
        positions: BTreeMap::from([
            (SHARED.into(), Point::default()),
            (keys[2].clone(), Point { x: 0, y: -100 }),
        ]),
        shared_size: Some(Size {
            width: 100,
            height: 100,
        }),
    };
    (state, keys)
}
