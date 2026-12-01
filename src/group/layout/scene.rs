//! Resolve arranged surfaces, overlapping displays, and touching edges for a workspace.

use super::{
    super::model::Workspace,
    Component, Contact, DisplayTarget, Layout, SHARED, Scene, Surface, configured_shared,
    geometry::{at, bottom, right, touching_segment, union, valid_world},
    native_target, shared_binding,
    stamp::{RoutingStamp, hash},
};
use crate::edge::{ScreenRect, Side};
use sha2::{Digest, Sha256};

pub(super) fn id(computer: &str, display: &str) -> String {
    format!("{computer}:{:x}", Sha256::digest(display.as_bytes()))
}

pub fn scene(state: &Workspace, layout: &Layout) -> Scene {
    let mut output = Scene::default();
    let bindings = state
        .members
        .keys()
        .filter(|key| configured_shared(state, key))
        .collect::<Vec<_>>();
    let size = layout.shared_size;
    let shared_origin = layout.positions.get(SHARED).copied();
    for (computer, member) in &state.members {
        let binding = shared_binding(state, computer);
        let participating = configured_shared(state, computer);
        let component = if participating { SHARED } else { computer };
        let origin = layout.positions.get(component).copied();
        let anchor = if participating {
            binding
                .and_then(|binding| binding.native.as_ref())
                .map(|native| native.rect)
        } else {
            member
                .node
                .devices
                .displays
                .iter()
                .filter_map(|display| display.native.as_ref())
                .map(|native| native.rect)
                .reduce(union)
        };
        for display in &member.node.devices.displays {
            if binding.is_some_and(|shared| shared.id == display.id) {
                continue;
            }
            let native = display.native.clone();
            let rect =
                origin
                    .zip(anchor)
                    .zip(native.as_ref())
                    .and_then(|((origin, anchor), native)| {
                        at(
                            native.rect,
                            anchor,
                            origin,
                            if participating { size } else { None },
                        )
                    });
            let target = DisplayTarget::Ordinary {
                computer: computer.clone(),
                display: display.id.clone(),
            };
            let reason = if !member.compatible() {
                Some("The computer is offline or needs an update".into())
            } else if rect.is_none() {
                Some("Arrange this component after exact display geometry is available".into())
            } else {
                native_target(state, &target)
                    .err()
                    .map(|error| error.to_string())
            };
            output.surfaces.push(Surface {
                id: id(computer, &display.id),
                label: format!("{} · {}", member.node.name, display.name),
                computer: Some(computer.clone()),
                component: component.into(),
                rect,
                target: Some(target),
                shared: false,
                online: member.online,
                available: reason.is_none(),
                reason,
                native,
            });
        }
    }
    if !bindings.is_empty() {
        let owner = state
            .confirmed_monitor
            .as_ref()
            .filter(|key| configured_shared(state, key))
            .cloned();
        let target = owner
            .clone()
            .map(|computer| DisplayTarget::Shared { computer });
        let native = target
            .as_ref()
            .and_then(|target| native_target(state, target).ok())
            .cloned();
        let rect = shared_origin
            .zip(size)
            .map(|(origin, size)| ScreenRect {
                x: origin.x,
                y: origin.y,
                width: size.width,
                height: size.height,
            })
            .filter(|rect| valid_world(*rect));
        let reason = if owner.is_none() {
            Some("Choose the computer currently shown on the shared monitor".into())
        } else if native.is_none() {
            Some("Exact input geometry is unavailable for the shared monitor".into())
        } else if rect.is_none() {
            Some("Arrange the shared monitor".into())
        } else {
            None
        };
        output.surfaces.push(Surface {
            id: SHARED.into(),
            label: "Shared monitor".into(),
            computer: owner.clone(),
            component: SHARED.into(),
            rect,
            target,
            shared: true,
            online: owner.as_ref().is_some_and(|key| state.members[key].online),
            available: reason.is_none(),
            reason,
            native,
        });
    }
    mark_overlaps(&mut output);
    collect_components(&mut output, state, layout);
    collect_contacts(&mut output);
    output.revision = RoutingStamp::capture(state, layout).revision();
    output
}

fn mark_overlaps(output: &mut Scene) {
    for first in 0..output.surfaces.len() {
        for second in first + 1..output.surfaces.len() {
            let a = &output.surfaces[first];
            let b = &output.surfaces[second];
            if let Some((ar, br)) = a.rect.zip(b.rect)
                && i64::from(ar.x) < right(br)
                && i64::from(br.x) < right(ar)
                && i64::from(ar.y) < bottom(br)
                && i64::from(br.y) < bottom(ar)
            {
                let reason = format!("Displays overlap: {} and {}", a.label, b.label);
                output.problems.push(reason.clone());
                for index in [first, second] {
                    output.surfaces[index].available = false;
                    output.surfaces[index].reason = Some(reason.clone());
                }
            }
        }
    }
}

fn collect_components(output: &mut Scene, state: &Workspace, layout: &Layout) {
    for surface in &output.surfaces {
        if let Some(component) = output
            .components
            .iter_mut()
            .find(|component| component.id == surface.component)
        {
            component.surfaces.push(surface.id.clone());
            component.bounds = match (component.bounds, surface.rect) {
                (Some(a), Some(b)) => Some(union(a, b)),
                (a, b) => a.or(b),
            };
        } else {
            output.components.push(Component {
                id: surface.component.clone(),
                label: if surface.component == SHARED {
                    "Shared monitor group".into()
                } else {
                    state.members[&surface.component].node.name.clone()
                },
                surfaces: vec![surface.id.clone()],
                bounds: surface.rect,
                origin: layout
                    .positions
                    .get(&surface.component)
                    .copied()
                    .unwrap_or_default(),
            });
        }
    }
}

fn collect_contacts(output: &mut Scene) {
    for source in &output.surfaces {
        for target in &output.surfaces {
            if source.id == target.id {
                continue;
            }
            if let Some((a, b)) = source.rect.zip(target.rect) {
                for side in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
                    let Some((start, end)) = touching_segment(a, b, side) else {
                        continue;
                    };
                    let identity = format!("{}|{}|{side:?}|{start}|{end}", source.id, target.id);
                    output.contacts.push(Contact {
                        from: source.id.clone(),
                        to: target.id.clone(),
                        side,
                        start,
                        end,
                        id: hash(identity.as_bytes()),
                    });
                }
            }
        }
    }
}
