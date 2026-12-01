//! Build edge routes and resolve a crossing to an exact native display entry.

use super::{
    super::model::{Key, Workspace},
    Activation, Contact, Scene, Surface,
    geometry::touching_segment,
    scene, shared_binding,
    stamp::{RoutingStamp, edge_policy},
};
use crate::edge::{Boundary, Crossing, Entry, Routes, Side};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;

#[derive(Debug, Default)]
pub struct RoutingCache {
    stamp: Option<RoutingStamp>,
    scene: Option<Scene>,
    routes: BTreeMap<Key, Routes>,
    #[cfg(test)]
    pub(super) builds: usize,
}
impl RoutingCache {
    pub fn routes_for(&mut self, state: &Workspace, computer: &str) -> Routes {
        if !routing_enabled(state) {
            return Routes {
                activation: state.activation,
                policy: edge_policy(state),
                ..Default::default()
            };
        }
        if !self
            .stamp
            .as_ref()
            .is_some_and(|stamp| stamp.matches(state))
        {
            self.stamp = Some(RoutingStamp::capture(state, &state.layout));
            self.scene = Some(scene(state, &state.layout));
            self.routes.clear();
            #[cfg(test)]
            {
                self.builds += 1;
            }
        }
        let scene = self.scene.as_ref().unwrap();
        let routes = self
            .routes
            .entry(computer.into())
            .or_insert_with(|| routes_from_scene(state, scene, computer));
        let mut routes = routes.clone();
        routes.activation = state.activation;
        routes
    }
}

fn opposite(side: Side) -> Side {
    match side {
        Side::Left => Side::Right,
        Side::Right => Side::Left,
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
    }
}
fn routable<'a>(scene: &'a Scene, contact: &Contact) -> Option<(&'a Surface, &'a Surface)> {
    let source = scene
        .surfaces
        .iter()
        .find(|surface| surface.id == contact.from)?;
    let target = scene
        .surfaces
        .iter()
        .find(|surface| surface.id == contact.to)?;
    (source.available && target.available).then_some((source, target))
}
pub fn routes_for(state: &Workspace, computer: &str) -> Routes {
    if !routing_enabled(state) {
        return Routes {
            activation: state.activation,
            policy: edge_policy(state),
            ..Default::default()
        };
    }
    let scene = scene(state, &state.layout);
    routes_from_scene(state, &scene, computer)
}

fn routing_enabled(state: &Workspace) -> bool {
    state.settings.edge
        && state.settings.mouse_enabled
        && state.layout.revision > 0
        && !state.switch_pending()
}
fn routes_from_scene(state: &Workspace, scene: &Scene, computer: &str) -> Routes {
    let mut routes = Routes {
        revision: scene.revision,
        activation: state.activation,
        boundaries: Vec::new(),
        policy: edge_policy(state),
    };
    for contact in &scene.contacts {
        if let Some((source, target)) = routable(scene, contact)
            && source.computer.as_deref() == Some(computer)
            && target.computer.as_deref() != Some(computer)
            && let Some(native) = &source.native
        {
            routes.boundaries.push(Boundary {
                id: contact.id,
                screen: native.rect,
                geometry: native.epoch,
                side: contact.side,
                start: contact.start,
                end: contact.end,
            });
        }
    }
    // The OS can still expose this PC's shared output while its physical input
    // shows another PC. Protect only that adjacent native segment; ordinary
    // same-PC boundaries remain the operating system's responsibility.
    if state.confirmed_monitor.as_deref() != Some(computer)
        && let Some(shared) =
            shared_binding(state, computer).and_then(|display| display.native.as_ref())
        && let Some(member) = state.members.get(computer)
    {
        for display in &member.node.devices.displays {
            if let Some(native) = &display.native
                && native.rect != shared.rect
                && member
                    .node
                    .devices
                    .displays
                    .iter()
                    .filter_map(|display| display.native.as_ref())
                    .filter(|screen| screen.rect == native.rect)
                    .count()
                    == 1
            {
                for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
                    if let Some((start, end)) = touching_segment(native.rect, shared.rect, side) {
                        let represented = routes
                            .boundaries
                            .iter()
                            .filter(|boundary| {
                                boundary.screen == native.rect
                                    && boundary.geometry == native.epoch
                                    && boundary.side == side
                            })
                            .copied()
                            .collect::<Vec<_>>();
                        let mut remaining = vec![(start, end)];
                        for boundary in represented {
                            remaining = remaining
                                .into_iter()
                                .flat_map(|(a, b)| {
                                    let mut pieces = Vec::new();
                                    if boundary.end <= a || boundary.start >= b {
                                        pieces.push((a, b));
                                    } else {
                                        if a < boundary.start {
                                            pieces.push((a, boundary.start));
                                        }
                                        if boundary.end < b {
                                            pieces.push((boundary.end, b));
                                        }
                                    }
                                    pieces
                                })
                                .collect();
                        }
                        for (start, end) in remaining {
                            if start < end {
                                routes.boundaries.push(Boundary {
                                    id: 0,
                                    screen: native.rect,
                                    geometry: native.epoch,
                                    side,
                                    start,
                                    end,
                                });
                            }
                        }
                    }
                }
            }
        }
    }
    if routes.validate().is_err() {
        routes.boundaries.clear();
    }
    routes
}

pub fn resolve_crossing(
    state: &Workspace,
    actor: &str,
    crossing: Crossing,
) -> Result<Option<Activation>> {
    ensure!(
        state.plan().input.as_deref() == Some(actor),
        "Only the current input owner may route an edge crossing"
    );
    if state.switch_pending()
        || !state.settings.edge
        || state.edge_paused
        || !state.settings.mouse_enabled
        || state.layout.revision == 0
        || crossing.activation != state.activation
    {
        return Ok(None);
    }
    let scene = scene(state, &state.layout);
    if crossing.revision != scene.revision {
        return Ok(None);
    }
    let Some(contact) = scene
        .contacts
        .iter()
        .find(|contact| contact.id == crossing.boundary)
    else {
        return Ok(None);
    };
    let (source, target) =
        routable(&scene, contact).context("The neighboring display is unavailable")?;
    ensure!(
        source.computer.as_deref() == state.active_input.as_deref(),
        "The edge belongs to another input target"
    );
    ensure!(
        routes_for(state, source.computer.as_deref().unwrap())
            .boundaries
            .iter()
            .any(
                |boundary| boundary.id == crossing.boundary && boundary.contains(crossing.position)
            ),
        "Unknown active edge boundary"
    );
    let native = source
        .native
        .as_ref()
        .context("Source screen geometry is unavailable")?;
    ensure!(
        Boundary {
            id: contact.id,
            screen: native.rect,
            geometry: native.epoch,
            side: contact.side,
            start: contact.start,
            end: contact.end
        }
        .contains(crossing.position),
        "The pointer is outside the neighboring edge segment"
    );
    let from = source.rect.unwrap();
    let to = target.rect.unwrap();
    let (from_start, from_span, to_start, to_span) = match contact.side {
        Side::Left | Side::Right => (from.y, from.height, to.y, to.height),
        Side::Top | Side::Bottom => (from.x, from.width, to.x, to.width),
    };
    let numerator = (i64::from(from_start) - i64::from(to_start)) * 65535
        + i64::from(crossing.position) * i64::from(from_span - 1);
    let position =
        ((numerator + i64::from(to_span - 1) / 2) / i64::from(to_span - 1)).clamp(0, 65535) as u16;
    let native = target
        .native
        .as_ref()
        .context("Destination screen geometry is unavailable")?;
    Ok(Some(Activation {
        target: target
            .target
            .clone()
            .context("Choose the shared monitor owner first")?,
        entry: Entry {
            screen: native.rect,
            geometry: native.epoch,
            side: opposite(contact.side),
            position,
        },
    }))
}
