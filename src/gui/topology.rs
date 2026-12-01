//! Shared workspace illustration. Motion runs only while the scene is visible.

mod cables;
mod glyphs;
mod layout;
mod motion;
mod scene;
#[cfg(test)]
mod tests;

pub(super) use glyphs::phone_glyph;
pub(super) use layout::Density;
#[cfg(any(debug_assertions, feature = "android-remote", test))]
pub(super) use scene::PHONE_RELAY_CAPABILITY;
#[cfg(feature = "android-remote")]
pub(super) use scene::PhoneState;
pub(super) use scene::{Scene, phone_id};

use self::{
    cables::cable,
    glyphs::{computer, display, fitted_text, keyboard, mouse_motion, waveform},
    layout::PhoneLayout,
    motion::{Phase, mouse_wave, phone_phase},
};
use super::view::{DeviceIcon, paint_device, palette, peer_color};
use crate::i18n::tr;
use eframe::egui::{self, Color32, Rect, RichText, Sense, Stroke};

const CYAN: Color32 = Color32::from_rgb(115, 215, 241);
// Let a cable pulse complete when a route changes before returning to idle.
const ROUTE_PULSE_SECONDS: f64 = 0.42;

/// Returns a requested input destination. All switching goes through existing actions.
pub(super) fn show(
    ui: &mut egui::Ui,
    scene: &Scene,
    density: Density,
    can_switch: bool,
) -> Option<String> {
    if scene.peers.is_empty() {
        return None;
    }
    let compact = density.is_tray();
    let show_legend = matches!(density, Density::Workspace { compression } if compression < 0.45);
    let dark = ui.visuals().dark_mode;
    let colors = palette(ui);
    let ink = colors.ink;
    let muted = colors.muted;
    let line = colors.line;
    let surface = colors.card;
    let id = ui.make_persistent_id("workspace-route-motion");
    let now = ui.input(|i| i.time);
    let reduced = ui.ctx().data(|data| {
        data.get_temp::<bool>(egui::Id::new("reduced-motion"))
            .unwrap_or(false)
    });
    let transition = ui.ctx().data_mut(|data| {
        let key = id.with("finite-transition");
        let (previous, until) =
            data.get_temp_mut_or_insert_with(key, || (scene.clone(), now + ROUTE_PULSE_SECONDS));
        if previous != scene {
            previous.clone_from(scene);
            *until = now + ROUTE_PULSE_SECONDS;
        }
        *until
    });
    let mut selected = None;
    egui::Frame::new()
        .fill(surface)
        .corner_radius(16)
        .stroke(Stroke::new(1.0, line))
        .inner_margin(density.size(10.0, 18.0, 12.0).round() as i8)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(tr("Your workspace"))
                        .size(if compact { 13.0 } else { 19.0 })
                        .strong(),
                )
                .on_hover_text(tr("Click a computer to switch"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !compact {
                        let online = scene.peers.iter().filter(|p| p.online).count();
                        ui.label(
                            RichText::new(format!("{online} {}", tr("connected")))
                                .small()
                                .color(muted),
                        );
                    }
                });
            });
            let cols = if compact {
                4
            } else {
                (ui.available_width() / density.size(175.0, 175.0, 154.0))
                    .floor()
                    .clamp(2.0, 4.0) as usize
            };
            let rows = scene.peers.len().div_ceil(cols.min(scene.peers.len()));
            let row_height = density.size(76.0, 126.0, 88.0);
            let phone_layout = PhoneLayout::new(ui.available_width(), scene.phones.len(), density);
            let height = density.size(202.0, 324.0, 226.0)
                + (rows - 1) as f32 * row_height
                + phone_layout.height;
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(ui.available_width(), height), Sense::hover());
            if !ui.is_rect_visible(rect) {
                return;
            }
            let painter = ui.painter_at(rect);
            let activity = if reduced {
                super::activity::Activity::default()
            } else {
                super::activity::read(ui)
            };
            let active_until = activity.released.iter().chain(&activity.clicked).fold(
                transition
                    .max(activity.moved + 0.85)
                    .max(activity.wheel + 0.6),
                |until, released| until.max(released + 0.6),
            );
            let enabled = !reduced && !ui.input(|i| i.viewport().minimized.unwrap_or(false));
            let feedback = motion::read(
                ui,
                now,
                active_until,
                std::array::from_fn(|i| {
                    (scene.ports[i].source.is_some() || scene.phone_shares(i))
                        && !scene.ports[i].muted
                        && !scene.ports[i].error
                }),
                &activity,
                enabled,
            );
            let (phone_phase, phone_animating) =
                phone_phase(ui, transition, now, enabled && !scene.phones.is_empty());
            let animating = feedback.animating || phone_animating;
            if animating {
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_millis(33));
            }
            let phase = animating.then_some(Phase {
                time: now,
                opacity: feedback.opacity,
            });
            let mouse_wave = mouse_wave(ui, &activity, now);
            let device_y = rect.bottom() - density.size(33.0, 69.0, 54.0);
            let slot_width = rect.width() / 5.0;
            let devices: Vec<_> = (0..5)
                .map(|i| egui::pos2(rect.left() + slot_width * (i as f32 + 0.5), device_y))
                .collect();
            let mut peer_rects = Vec::new();
            for (row, peers) in scene.peers.chunks(cols).enumerate() {
                let width = rect.width() / peers.len() as f32;
                for (col, _) in peers.iter().enumerate() {
                    let center = egui::pos2(
                        rect.left() + width * (col as f32 + 0.5),
                        rect.top() + row as f32 * row_height + row_height * 0.47,
                    );
                    peer_rects.push(Rect::from_center_size(
                        center,
                        egui::vec2(
                            (width - 10.0).min(if compact { 95.0 } else { 205.0 }),
                            row_height - 12.0,
                        ),
                    ));
                }
            }
            let phone_rects = phone_layout.bounds(rect, rows as f32 * row_height);
            let split = rect.bottom() - density.size(68.0, 132.0, 108.0);
            let device_anchor = egui::vec2(0.0, density.size(17.0, 34.0, 26.0));
            painter.line_segment(
                [
                    egui::pos2(rect.left(), split),
                    egui::pos2(rect.right(), split),
                ],
                Stroke::new(1.0, line.gamma_multiply(0.6)),
            );
            // Source -> shared device, then shared device -> receiving computer.
            // A muted or unavailable route stays visible without suggesting activity.
            for (index, port) in scene.ports.iter().enumerate() {
                let Some(source) = scene
                    .peers
                    .iter()
                    .position(|p| port.source.as_ref() == Some(&p.key) && p.available)
                else {
                    continue;
                };
                let color =
                    super::view::contrast_color(peer_color(scene.peers[source].color_index), dark);
                let active_phase = phase
                    .map(|phase| Phase {
                        opacity: feedback.ports[index],
                        ..phase
                    })
                    .filter(|phase| phase.opacity > 0.0);
                let device = devices[index] - device_anchor;
                let start = peer_rects[source].center_bottom()
                    + egui::vec2((index as f32 - 2.0) * if compact { 3.0 } else { 6.0 }, 0.0);
                cable(
                    &painter,
                    [start, device - egui::vec2(3.0, 0.0)],
                    color,
                    active_phase,
                    false,
                    compact,
                    index,
                );
                for destination in &port.destinations {
                    let Some(target) = scene
                        .peers
                        .iter()
                        .position(|p| p.key == *destination && p.available)
                    else {
                        continue;
                    };
                    let end = peer_rects[target].center_bottom()
                        + egui::vec2((index as f32 - 2.0) * if compact { 3.0 } else { 6.0 }, 0.0);
                    cable(
                        &painter,
                        [device + egui::vec2(3.0, 0.0), end],
                        color.gamma_multiply(0.65),
                        active_phase,
                        true,
                        compact,
                        index,
                    );
                }
            }
            // Phones supply input independently of the physical keyboard host.
            // Reuse the shared input hubs, then follow the selected PC; local
            // remotes have one direct route to their owning computer instead.
            let phone_color = super::view::contrast_color(CYAN, dark);
            let mut phone_destinations = std::collections::BTreeSet::new();
            for (phone, bounds) in scene.phones.iter().zip(&phone_rects) {
                if !phone.connected || phone.shared && scene.pending {
                    continue;
                }
                let Some(target) = phone.target.as_ref().and_then(|target| {
                    scene
                        .peers
                        .iter()
                        .position(|peer| &peer.key == target && peer.available)
                }) else {
                    continue;
                };
                if !phone.shared {
                    cable(
                        &painter,
                        [bounds.center_top(), peer_rects[target].center_bottom()],
                        phone_color.gamma_multiply(0.65),
                        phone_phase,
                        true,
                        compact,
                        target,
                    );
                    continue;
                }
                for index in [2, 3] {
                    if index == 2 && !phone.keyboard || index == 3 && !phone.mouse {
                        continue;
                    }
                    let hub = devices[index] - device_anchor;
                    cable(
                        &painter,
                        [bounds.center_bottom(), hub - egui::vec2(3.0, 0.0)],
                        phone_color.gamma_multiply(0.72),
                        phone_phase,
                        false,
                        compact,
                        index,
                    );
                    let target_key = &scene.peers[target].key;
                    if !scene.ports[index].destinations.contains(target_key)
                        && phone_destinations.insert((target_key.clone(), index))
                    {
                        let end = peer_rects[target].center_bottom()
                            + egui::vec2(
                                (index as f32 - 2.0) * if compact { 3.0 } else { 6.0 },
                                0.0,
                            );
                        cable(
                            &painter,
                            [hub + egui::vec2(3.0, 0.0), end],
                            phone_color.gamma_multiply(0.45),
                            phone_phase,
                            true,
                            compact,
                            index,
                        );
                    }
                }
            }
            for (index, peer) in scene.peers.iter().enumerate() {
                let bounds = peer_rects[index];
                let response = ui.interact(bounds, id.with(&peer.key), Sense::click());
                let actionable = can_switch && peer.available && !scene.pending;
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Button,
                        actionable,
                        format!("{} · {}", tr("Switch here"), peer.name),
                    )
                });
                if response.clicked() && actionable {
                    selected = Some(peer.key.clone());
                }
                let hovered = response.hovered() && actionable;
                let peer_color = super::view::contrast_color(peer_color(peer.color_index), dark);
                let outline = if peer.active || hovered {
                    colors.accent
                } else {
                    line
                };
                let tile = if peer.active {
                    colors.selection
                } else {
                    colors.bg
                };
                painter.rect_filled(bounds, 12, tile);
                painter.rect_stroke(
                    bounds,
                    12,
                    Stroke::new(if peer.active { 1.5 } else { 1.0 }, outline),
                    egui::StrokeKind::Inside,
                );
                let name_rect = Rect::from_min_size(
                    bounds.min + egui::vec2(6.0, 7.0),
                    egui::vec2(bounds.width() - 12.0, 20.0),
                );
                fitted_text(
                    &painter,
                    name_rect,
                    &peer.name,
                    if compact { 11.0 } else { 15.0 },
                    if peer.available { ink } else { muted },
                );
                let color = if peer.available {
                    peer_color
                } else {
                    muted.gamma_multiply(0.5)
                };
                computer(
                    &painter,
                    bounds.center() + egui::vec2(0.0, density.size(3.0, 1.0, 4.0)),
                    &peer.platform,
                    density.size(0.48, 1.0, 0.55),
                    [color, tile],
                    peer.host,
                    if peer.available { phase } else { None },
                );
                let status = if !peer.online {
                    tr("Offline")
                } else if !peer.available {
                    tr("Unavailable")
                } else if peer.active {
                    tr(if compact {
                        "Input target"
                    } else {
                        "In control"
                    })
                } else if peer.host {
                    tr("Device host")
                } else {
                    tr("Connected")
                };
                fitted_text(
                    &painter,
                    Rect::from_min_size(
                        egui::pos2(
                            bounds.left() + 4.0,
                            bounds.bottom() - density.size(17.0, 27.0, 22.0),
                        ),
                        egui::vec2(bounds.width() - 8.0, 20.0),
                    ),
                    &status,
                    if compact { 9.0 } else { 11.0 },
                    if peer.active || peer.host {
                        color
                    } else {
                        muted
                    },
                );
                if peer.local && !compact {
                    painter.circle_filled(
                        bounds.right_top() + egui::vec2(-10.0, 10.0),
                        2.5,
                        colors.accent,
                    );
                }
                if response.has_focus() {
                    painter.rect_stroke(
                        bounds.expand(3.0),
                        14,
                        Stroke::new(2.0, colors.accent),
                        egui::StrokeKind::Inside,
                    );
                }
                response
                    .on_hover_cursor(if actionable {
                        egui::CursorIcon::PointingHand
                    } else {
                        egui::CursorIcon::Default
                    })
                    .on_hover_text(format!(
                        "{} · {}{}",
                        peer.name,
                        status,
                        if peer.local {
                            format!(" · {}", tr("This PC"))
                        } else {
                            String::new()
                        }
                    ));
            }
            for (phone, bounds) in scene.phones.iter().zip(&phone_rects) {
                let available = phone.connected && phone.target.is_some();
                let color = if available {
                    phone_color
                } else {
                    muted.gamma_multiply(0.65)
                };
                painter.rect_filled(*bounds, if compact { 9 } else { 11 }, surface);
                painter.rect_filled(
                    *bounds,
                    if compact { 9 } else { 11 },
                    color.gamma_multiply(if available { 0.055 } else { 0.025 }),
                );
                painter.rect_stroke(
                    *bounds,
                    if compact { 9 } else { 11 },
                    Stroke::new(
                        1.0,
                        color.gamma_multiply(if available { 0.42 } else { 0.2 }),
                    ),
                    egui::StrokeKind::Inside,
                );
                let icon = Rect::from_center_size(
                    egui::pos2(
                        bounds.left() + density.size(17.0, 24.0, 18.0),
                        bounds.center().y,
                    ),
                    egui::vec2(
                        density.size(14.0, 19.0, 15.0),
                        density.size(26.0, 36.0, 27.0),
                    ),
                );
                phone_glyph(&painter, icon, color, surface);
                let text = bounds.shrink2(egui::vec2(if compact { 5.0 } else { 8.0 }, 4.0));
                let text = Rect::from_min_max(egui::pos2(icon.right() + 5.0, text.top()), text.max);
                fitted_text(
                    &painter,
                    Rect::from_min_size(text.min, egui::vec2(text.width(), text.height() * 0.5)),
                    &phone.name,
                    if compact { 10.5 } else { 13.0 },
                    if available { ink } else { muted },
                );
                let target_name = phone
                    .target
                    .as_ref()
                    .and_then(|target| scene.peers.iter().find(|peer| &peer.key == target))
                    .map(|peer| peer.name.as_str());
                let status = if !phone.connected {
                    tr("Offline")
                } else if phone.shared && scene.pending {
                    tr("Switching…")
                } else if let Some(target) = target_name {
                    format!(
                        "{} · {target}",
                        tr(if phone.shared { "Shared" } else { "Local" })
                    )
                } else {
                    tr("Unavailable")
                };
                fitted_text(
                    &painter,
                    Rect::from_min_size(
                        egui::pos2(text.left(), text.center().y),
                        egui::vec2(text.width(), text.height() * 0.5),
                    ),
                    &status,
                    if compact { 9.0 } else { 10.5 },
                    muted,
                );
                let owner = scene
                    .peers
                    .iter()
                    .find(|peer| peer.key == phone.owner)
                    .map(|peer| peer.name.as_str())
                    .unwrap_or("");
                let response = ui.interact(
                    *bounds,
                    id.with(("phone-source", &phone.owner, &phone.key)),
                    Sense::hover(),
                );
                response.widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::WidgetType::Label,
                        available,
                        format!(
                            "{} · {} · {owner} · {status}",
                            phone.name,
                            tr("Phone remote")
                        ),
                    )
                });
                response.on_hover_text(format!(
                    "{} · {}\n{} · {owner}\n{status}",
                    phone.name,
                    tr("Phone remote"),
                    tr("Connected through")
                ));
            }
            for (index, port) in scene.ports.iter().enumerate() {
                let center = devices[index];
                let color = port
                    .source
                    .as_ref()
                    .and_then(|key| scene.peers.iter().find(|p| &p.key == key))
                    .map(|p| super::view::contrast_color(peer_color(p.color_index), dark))
                    .unwrap_or_else(|| {
                        if scene.phone_shares(index) {
                            phone_color
                        } else {
                            muted.gamma_multiply(0.5)
                        }
                    });
                let color = if port.muted || port.error {
                    muted
                } else {
                    color
                };
                let response = ui.interact(
                    Rect::from_center_size(
                        center,
                        egui::vec2(slot_width - 5.0, density.size(65.0, 125.0, 96.0)),
                    ),
                    id.with(index),
                    Sense::hover(),
                );
                if index == 1 {
                    display(
                        &painter,
                        center - egui::vec2(0.0, density.size(10.0, 21.0, 17.0)),
                        if compact {
                            0.46
                        } else {
                            (slot_width / 158.0).min(density.size(1.15, 1.15, 0.78))
                        },
                        color,
                        surface,
                        &port.caption,
                        phase,
                    );
                } else {
                    let icon = match index {
                        0 => DeviceIcon::Headphones,
                        2 => DeviceIcon::Keyboard,
                        3 => DeviceIcon::Mouse,
                        _ => DeviceIcon::Microphone,
                    };
                    let scale = density.size(0.95, 1.85, 1.35);
                    let icon_center = center - egui::vec2(0.0, density.size(3.0, 10.0, 8.0));
                    if index == 2 {
                        keyboard(
                            &painter,
                            center - egui::vec2(0.0, 8.0),
                            density.size(0.48, 1.18, 0.85),
                            [color, surface],
                            &feedback.keys,
                            phase,
                        );
                    } else {
                        paint_device(&painter, icon, icon_center, scale, color);
                    }
                    if index == 3 {
                        mouse_motion(
                            &painter,
                            icon_center,
                            scale,
                            color,
                            &mouse_wave,
                            &feedback,
                            phase,
                        );
                    }
                    if matches!(index, 0 | 4)
                        && feedback.ports[index] > 0.0
                        && let Some(phase) = phase
                    {
                        waveform(
                            &painter,
                            icon_center,
                            scale,
                            color.gamma_multiply(feedback.ports[index]),
                            phase.time.rem_euclid(std::f64::consts::TAU / 8.0) as f32,
                            index,
                        );
                    }
                }
                if port.muted || port.error {
                    painter.line_segment(
                        [
                            center + egui::vec2(-14.0, 12.0),
                            center + egui::vec2(14.0, -16.0),
                        ],
                        Stroke::new(1.5, color),
                    );
                }
                let label =
                    tr(["Sound", "Shared monitor", "Keyboard", "Mouse", "Microphone"][index]);
                let label_y = center.y + density.size(21.0, 43.0, 29.0);
                fitted_text(
                    &painter,
                    Rect::from_center_size(
                        egui::pos2(center.x, label_y),
                        egui::vec2(slot_width - 4.0, 20.0),
                    ),
                    &label,
                    if compact { 9.0 } else { 12.0 },
                    ink,
                );
                if !compact {
                    fitted_text(
                        &painter,
                        Rect::from_center_size(
                            egui::pos2(center.x, label_y + density.size(19.0, 19.0, 15.0)),
                            egui::vec2(slot_width - 8.0, 18.0),
                        ),
                        &if port.source.is_some() {
                            port.caption.clone()
                        } else if scene.phone_shares(index) {
                            tr("Phone remotes")
                        } else {
                            tr("Not shared")
                        },
                        10.0,
                        muted,
                    );
                }
                response.on_hover_text(format!(
                    "{} · {}",
                    label,
                    if port.source.is_some() {
                        port.caption.clone()
                    } else if scene.phone_shares(index) {
                        tr("Phone remotes")
                    } else {
                        tr("Not shared")
                    }
                ));
            }
            if show_legend {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(tr("Device host / shared devices / receiving computers"))
                            .size(11.0)
                            .color(muted),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            RichText::new(tr("Click a computer to switch"))
                                .size(11.0)
                                .color(colors.accent),
                        );
                    });
                });
            }
        });
    selected
}
