//! Diagram for the shared devices in a legacy pair.

use super::{
    device_icons::{headphones, keyboard, microphone, monitor, mouse, tower},
    theme::{contrast_color, palette, peer_color},
};
use crate::gui::Desktop;
use eframe::egui::{self, FontId, Stroke, Vec2};

impl Desktop {
    pub(super) fn diagram(&self, ui: &mut egui::Ui) {
        let local = self.local_node();
        let remote = self.pair.remote.as_ref();
        let shared_monitor = remote
            .map(|r| crate::workspace::Plan::common_monitor(&local, r))
            .unwrap_or(self.prefs.workspace.shared.monitor_enabled);
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(
                ui.available_width(),
                if shared_monitor { 250.0 } else { 225.0 },
            ),
            egui::Sense::hover(),
        );
        let painter = ui.painter();
        let colors = palette(ui);
        let plan = self.pair.plan.as_ref();
        let synced = self.pair.synced;
        let dark = ui.visuals().dark_mode;
        let muted = colors.muted.gamma_multiply(0.5);
        let mut nodes = vec![(&local, true, muted)];
        if let Some(remote) = remote {
            nodes.push((remote, false, muted));
        }
        if let Some(plan) = plan {
            for (node, _, color) in &mut nodes {
                *color = if synced {
                    contrast_color(peer_color(usize::from(node.key == plan.purple)), dark)
                } else {
                    muted
                };
            }
        }
        let device_color = |key: Option<&str>| {
            nodes
                .iter()
                .find(|(node, _, _)| Some(node.key.as_str()) == key)
                .map(|(_, _, color)| *color)
                .unwrap_or(muted)
        };
        let side = if shared_monitor { 0.16 } else { 0.24 };
        let left = egui::pos2(
            rect.left() + rect.width() * side,
            rect.top() + if shared_monitor { 90.0 } else { 80.0 },
        );
        let right = egui::pos2(rect.right() - rect.width() * side, left.y);
        let middle = egui::pos2(rect.center().x, left.y);
        if shared_monitor {
            let owner =
                remote.and_then(|r| crate::workspace::Plan::monitor_owner(&local, r, synced));
            for (index, center) in [left, right].into_iter().enumerate() {
                let active = nodes
                    .get(index)
                    .is_some_and(|(n, _, _)| Some(n.key.as_str()) == owner);
                painter.line_segment(
                    [center, middle],
                    Stroke::new(
                        if active { 2.0 } else { 1.0 },
                        if active {
                            device_color(owner)
                        } else {
                            colors.line
                        },
                    ),
                );
            }
            monitor(
                painter,
                middle,
                (rect.width() * 0.29).min(208.0),
                device_color(owner),
                colors.bg,
            );
            painter.text(
                middle - Vec2::new(0.0, 12.0),
                egui::Align2::CENTER_CENTER,
                crate::i18n::tr("Общий монитор"),
                FontId::proportional(14.0),
                colors.ink,
            );
            let caption = nodes
                .iter()
                .find(|(n, _, _)| Some(n.key.as_str()) == owner)
                .map(|(n, _, _)| n.name.chars().take(22).collect::<String>())
                .unwrap_or_else(|| {
                    crate::i18n::tr(if remote.is_none() {
                        "Waiting for the other PC"
                    } else {
                        remote
                            .map(|remote| {
                                crate::workspace::Plan::monitor_setup(&local, remote).caption()
                            })
                            .unwrap_or("Waiting for the other PC")
                    })
                });
            painter.text(
                middle + Vec2::new(0.0, 14.0),
                egui::Align2::CENTER_CENTER,
                caption,
                FontId::proportional(12.0),
                if owner.is_some() {
                    device_color(owner)
                } else {
                    colors.muted
                },
            );
        } else {
            painter.line_segment(
                [left, right],
                Stroke::new(1.5, if synced { colors.accent } else { colors.line }),
            );
            painter.circle_filled(middle, 21.0, colors.card);
            painter.text(
                middle,
                egui::Align2::CENTER_CENTER,
                "↔",
                FontId::proportional(25.0),
                if synced { colors.ink } else { muted },
            );
        }
        for index in 0..2 {
            let center = if index == 0 { left } else { right };
            let entry = nodes.get(index);
            let node = entry.map(|(n, _, _)| *n);
            let own = entry.is_some_and(|(_, own, _)| *own);
            let color = entry.map(|(_, _, color)| *color).unwrap_or(muted);
            if shared_monitor {
                tower(painter, center, color, colors.bg);
            } else {
                monitor(
                    painter,
                    center,
                    (rect.width() * 0.32).min(216.0),
                    color,
                    colors.bg,
                );
            }
            let name = node
                .map(|n| {
                    n.name
                        .chars()
                        .take(if shared_monitor { 22 } else { 25 })
                        .collect::<String>()
                })
                .unwrap_or_else(|| crate::i18n::tr("Другой компьютер"));
            painter.text(
                center + Vec2::new(0.0, if shared_monitor { 65.0 } else { -10.0 }),
                egui::Align2::CENTER_CENTER,
                name,
                FontId::proportional(if shared_monitor { 14.0 } else { 16.0 }),
                colors.ink,
            );
            painter.text(
                center + Vec2::new(0.0, if shared_monitor { 84.0 } else { 16.0 }),
                egui::Align2::CENTER_CENTER,
                crate::i18n::tr(if own {
                    "Этот компьютер"
                } else if synced {
                    "Другой компьютер"
                } else {
                    "Ожидает подключения"
                }),
                FontId::proportional(11.0),
                color,
            );
            let icon_y = rect.top() + if shared_monitor { 210.0 } else { 177.0 };
            let devices = node
                .zip(remote)
                .zip(plan)
                .map(|((node, remote), plan)| {
                    plan.input_devices(node, if own { remote } else { &local }, synced)
                })
                .unwrap_or_default();
            keyboard(
                painter,
                egui::pos2(center.x - 62.0, icon_y),
                device_color(devices.keyboard),
            );
            mouse(
                painter,
                egui::pos2(center.x - 19.0, icon_y),
                device_color(devices.mouse),
            );
            let audio = synced
                && plan
                    .is_some_and(|p| node.is_some_and(|n| p.audio_output.as_ref() == Some(&n.key)));
            headphones(
                painter,
                egui::pos2(center.x + 24.0, icon_y),
                if audio { color } else { muted },
            );
            let microphone_origin = if synced {
                if node.is_some_and(|n| n.microphone_active) {
                    plan.and_then(|p| p.microphone_source.as_deref())
                } else {
                    node.filter(|n| n.hardware.microphone_score > 0)
                        .map(|n| n.key.as_str())
                }
            } else {
                None
            };
            microphone(
                painter,
                egui::pos2(center.x + 66.0, icon_y),
                device_color(microphone_origin),
            );
            let output_level = plan
                .and_then(|p| p.audio_output.as_deref())
                .map(|key| self.prefs.workspace.shared.audio_level(key));
            if audio
                && nodes.iter().all(|(n, _, _)| n.audio_playing)
                && output_level.is_some_and(|level| !level.muted && level.volume > 0)
            {
                for (offset, origin) in [
                    (18.0, plan.map(|p| p.purple.as_str())),
                    (29.0, plan.map(|p| p.green.as_str())),
                ] {
                    let level = self
                        .prefs
                        .workspace
                        .shared
                        .audio_level(origin.unwrap_or_default());
                    if !level.muted && level.volume > 0 {
                        painter.circle_filled(
                            egui::pos2(center.x + offset, icon_y + 24.0),
                            3.5,
                            device_color(origin),
                        );
                    }
                }
            }
        }
        painter.text(
            egui::pos2(rect.center().x, rect.top() + 12.0),
            egui::Align2::CENTER_CENTER,
            crate::i18n::tr(if synced {
                "Цвет устройства показывает, с какого оно ПК"
            } else {
                "До подключения и синхронизации всё серое"
            }),
            FontId::proportional(11.0),
            colors.muted,
        );
    }
}
