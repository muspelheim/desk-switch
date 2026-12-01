//! Workspace overview, consent prompt and computer cards.

use super::Group;
use crate::{
    group::net::Action,
    gui::{Desktop, Page, topology, view},
    i18n::tr,
};
use eframe::egui::{self, RichText};

impl Group {
    pub(super) fn connection_status(&self, ui: &mut egui::Ui) {
        if let Some(status) = self.coordination.filter(|status| !status.writable) {
            let enough = status.online >= status.quorum;
            ui.strong(tr(if enough {
                "Reconnecting…"
            } else {
                "Waiting for another computer"
            }));
            ui.weak(format!(
                "{}: {} / {}",
                tr("Connected / needed"),
                status.online,
                status.quorum,
            ));
            ui.weak(tr(if enough {
                "Shared controls will be available after reconnecting."
            } else {
                "Connect another saved computer to change shared settings."
            }));
        }
    }
}

impl Desktop {
    pub(in crate::gui) fn group_overview(&mut self, ui: &mut egui::Ui, viewport_height: f32) {
        ui.spacing_mut().item_spacing.y = 8.0;
        let top = ui.next_widget_position().y;
        self.group.connection_status(ui);
        let now = std::time::Instant::now();
        self.group.requests.retain(|(deadline, _)| *deadline > now);
        if let Some((_, request)) = self.group.requests.front().cloned() {
            egui::Frame::group(ui.style())
                .inner_margin(16)
                .show(ui, |ui| {
                    ui.strong(format!("{} · {}", tr("Connection request"), request.name));
                    ui.label(format!("{}: {}", tr("Security code"), request.code));
                    ui.horizontal(|ui| {
                        for (text, accept) in [("Codes match", true), ("Decline", false)] {
                            if ui.button(tr(text)).clicked()
                                && let Some(service) = &self.group.service
                            {
                                match service.approve(request.id, accept) {
                                    Ok(()) => {
                                        self.group.requests.pop_front();
                                    }
                                    Err(error) => self.notice = Some((format!("{error:#}"), true)),
                                }
                            }
                        }
                    });
                });
        }
        let Some(state) = self.group.workspace.clone() else {
            ui.label(tr("Starting workspace…"));
            return;
        };
        let members = state.members.values().collect::<Vec<_>>();
        let scene = topology::Scene::from_workspace(&state, &self.public_key);
        let visible_height = viewport_height - (ui.next_widget_position().y - top);
        if let Some(key) = topology::show(
            ui,
            &scene,
            topology::Density::workspace(visible_height),
            self.group.writable() && !state.switch_pending(),
        ) {
            self.group_action(Action::Activate { key });
        }
        self.group_sharing_controls(ui, &state, &members);
        self.computer_cards(ui, &members);
    }

    fn computer_cards(&mut self, ui: &mut egui::Ui, members: &[&crate::group::model::Member]) {
        let columns = ((ui.available_width() + 8.0) / 176.0)
            .floor()
            .clamp(1.0, 4.0) as usize;
        let width = (ui.available_width() - 8.0 * (columns - 1) as f32) / columns as f32;
        for (row_index, row) in members.chunks(columns).enumerate() {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (col, member) in row.iter().enumerate() {
                    ui.allocate_ui_with_layout(
                        egui::vec2(width, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::Frame::new()
                                .inner_margin(8)
                                .corner_radius(10)
                                .fill(ui.visuals().window_fill())
                                .show(ui, |ui| {
                                    ui.set_width(width - 16.0);
                                    ui.spacing_mut().item_spacing = egui::vec2(6.0, 5.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&member.node.name).strong().color(
                                                view::contrast_color(
                                                    view::peer_color(row_index * columns + col),
                                                    ui.visuals().dark_mode,
                                                ),
                                            ),
                                        )
                                        .truncate(),
                                    );
                                    view::attached_devices(ui, member);
                                    if self
                                        .group
                                        .incompatible_workspaces
                                        .contains_key(&member.node.key)
                                        || member.online && !member.compatible()
                                    {
                                        ui.colored_label(
                                            ui.visuals().warn_fg_color,
                                            tr("Update required"),
                                        );
                                    } else if member.node.input_error.is_some()
                                        && ui
                                            .link(tr("Keyboard and mouse need attention."))
                                            .clicked()
                                    {
                                        self.group.selected = member.node.key.clone();
                                        self.page = Page::Diagnostics;
                                    }
                                    ui.horizontal_wrapped(|ui| {
                                        if ui
                                            .add(
                                                egui::Button::new(tr("Settings"))
                                                    .min_size(egui::vec2(0.0, 32.0)),
                                            )
                                            .clicked()
                                        {
                                            self.transfers.close();
                                            self.group.add_open = false;
                                            self.group.selected = member.node.key.clone();
                                            self.page = Page::Application;
                                        }
                                        self.transfer_card_action(
                                            ui,
                                            &member.node.key,
                                            member.compatible(),
                                        );
                                    });
                                    if member.node.monitor_error.is_some() {
                                        if ui.small_button(tr("Retry switch")).clicked() {
                                            self.group_action(Action::Activate {
                                                key: member.node.key.clone(),
                                            });
                                        }
                                        ui.colored_label(
                                            ui.visuals().error_fg_color,
                                            tr("Monitor switch failed"),
                                        );
                                    }
                                });
                        },
                    );
                }
            });
        }
    }
}
