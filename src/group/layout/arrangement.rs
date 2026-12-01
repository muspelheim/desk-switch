//! Default placement, validation, and snapping of rigid display components.

use super::{
    super::model::Workspace,
    LIMIT, Layout, Point, SHARED, Size, configured_shared,
    geometry::{at, bottom, right, union},
    scene, shared_binding,
};
use crate::edge::ScreenRect;
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

fn local_bounds(state: &Workspace, layout: &Layout, component: &str) -> Option<ScreenRect> {
    if component != SHARED {
        let bounds = state
            .members
            .get(component)?
            .node
            .devices
            .displays
            .iter()
            .filter_map(|display| display.native.as_ref())
            .map(|native| native.rect)
            .reduce(union)?;
        return Some(ScreenRect {
            x: 0,
            y: 0,
            width: bounds.width,
            height: bounds.height,
        });
    }
    let size = layout.shared_size?;
    let mut bounds = ScreenRect {
        x: 0,
        y: 0,
        width: size.width,
        height: size.height,
    };
    for computer in state
        .members
        .keys()
        .filter(|key| configured_shared(state, key))
    {
        if let Some(shared) =
            shared_binding(state, computer).and_then(|display| display.native.as_ref())
        {
            for native in state.members[computer]
                .node
                .devices
                .displays
                .iter()
                .filter_map(|display| display.native.as_ref())
            {
                if let Some(rect) = at(native.rect, shared.rect, Point::default(), Some(size)) {
                    bounds = union(bounds, rect);
                }
            }
        }
    }
    Some(bounds)
}

pub fn draft(state: &Workspace) -> Layout {
    let mut layout = state.layout.clone();
    if layout.shared_size.is_none() {
        layout.shared_size = state
            .members
            .keys()
            .filter_map(|key| shared_binding(state, key))
            .filter_map(|display| display.native.as_ref())
            .next()
            .map(|native| Size {
                width: native.rect.width,
                height: native.rect.height,
            });
    }
    let known = state
        .members
        .keys()
        .map(|key| {
            if configured_shared(state, key) {
                SHARED.to_owned()
            } else {
                key.clone()
            }
        })
        .collect::<BTreeSet<_>>();
    layout.positions.retain(|key, _| known.contains(key));
    let mut x = layout
        .positions
        .iter()
        .filter_map(|(key, origin)| {
            local_bounds(state, &layout, key).map(|bounds| i64::from(origin.x) + right(bounds) + 64)
        })
        .max()
        .unwrap_or(0)
        .clamp(0, i64::from(LIMIT)) as i32;
    for key in state.members.keys() {
        let component = if configured_shared(state, key) {
            SHARED
        } else {
            key
        };
        if !layout.positions.contains_key(component) {
            let bounds = local_bounds(state, &layout, component);
            let origin = bounds
                .map(|bounds| Point {
                    x: x.saturating_sub(bounds.x),
                    y: bounds.y.saturating_neg(),
                })
                .unwrap_or(Point { x, y: 0 });
            layout.positions.insert(component.into(), origin);
            x = x
                .saturating_add(
                    bounds
                        .map(|bounds| bounds.width.min(LIMIT as u32) as i32)
                        .unwrap_or(0),
                )
                .saturating_add(64);
        }
    }
    layout
}

pub fn validate(state: &Workspace, layout: &Layout) -> Result<()> {
    layout.validate_shape()?;
    ensure!(
        layout.revision < u64::MAX,
        "Display arrangement revision exhausted"
    );
    if let Some(size) = layout.shared_size {
        ensure!(
            size.width >= 2 && size.height >= 2 && size.width <= 65536 && size.height <= 65536,
            "Invalid shared display size"
        );
    }
    let expected = state
        .members
        .keys()
        .map(|key| {
            if configured_shared(state, key) {
                SHARED.to_owned()
            } else {
                key.clone()
            }
        })
        .collect::<BTreeSet<_>>();
    ensure!(
        layout.positions.len() <= expected.len()
            && layout.positions.keys().all(|key| expected.contains(key)),
        "Unknown display arrangement component"
    );
    ensure!(layout.positions.values().all(|point|point.x.abs_diff(0)<=LIMIT as u32 && point.y.abs_diff(0)<=LIMIT as u32),"Display arrangement is out of range");
    for (component, origin) in &layout.positions {
        if let Some(bounds) = local_bounds(state, layout, component) {
            let x = i64::from(origin.x) + i64::from(bounds.x);
            let y = i64::from(origin.y) + i64::from(bounds.y);
            ensure!(
                x >= -i64::from(LIMIT)
                    && y >= -i64::from(LIMIT)
                    && x + i64::from(bounds.width) <= i64::from(LIMIT)
                    && y + i64::from(bounds.height) <= i64::from(LIMIT),
                "Display component is out of range"
            );
        }
    }
    let scene = scene(state, layout);
    ensure!(scene.problems.is_empty(), "{}", scene.problems.join("; "));
    Ok(())
}
pub fn move_component(
    state: &Workspace,
    layout: &Layout,
    component: &str,
    mut origin: Point,
    snap: i32,
) -> Layout {
    origin.x = origin.x.clamp(-LIMIT, LIMIT);
    origin.y = origin.y.clamp(-LIMIT, LIMIT);
    let before = scene(state, layout);
    if snap > 0
        && let Some(bounds) = before
            .components
            .iter()
            .find(|found| found.id == component)
            .and_then(|component| component.bounds)
    {
        let old = layout.positions.get(component).copied().unwrap_or_default();
        let proposed = ScreenRect {
            x: bounds.x.saturating_add(origin.x.saturating_sub(old.x)),
            y: bounds.y.saturating_add(origin.y.saturating_sub(old.y)),
            ..bounds
        };
        let mut dx = 0i64;
        let mut dy = 0i64;
        for target in before
            .surfaces
            .iter()
            .filter(|surface| surface.component != component)
            .filter_map(|surface| surface.rect)
        {
            for difference in [
                right(target) - i64::from(proposed.x),
                i64::from(target.x) - right(proposed),
            ] {
                if difference.abs() <= i64::from(snap) && (dx == 0 || difference.abs() < dx.abs()) {
                    dx = difference;
                }
            }
            for difference in [
                bottom(target) - i64::from(proposed.y),
                i64::from(target.y) - bottom(proposed),
            ] {
                if difference.abs() <= i64::from(snap) && (dy == 0 || difference.abs() < dy.abs()) {
                    dy = difference;
                }
            }
        }
        origin.x = origin.x.saturating_add(dx as i32);
        origin.y = origin.y.saturating_add(dy as i32);
    }
    let mut moved = layout.clone();
    moved.positions.insert(component.into(), origin);
    moved
}
