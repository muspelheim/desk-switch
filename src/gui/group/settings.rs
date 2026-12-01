//! Workspace settings, local recovery and display layout entry points.

mod application;
mod devices;

use super::sharing::edge_settings;
use crate::{
    group::net::Action,
    gui::{Action as WindowAction, Desktop, Page},
    i18n::tr,
};
use eframe::egui;

impl Desktop {
    pub(in crate::gui) fn group_settings(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        if self.group.removed {
            ui.label(tr("This computer was removed from the workspace."));
            self.workspace_recovery(ui, &ctx);
            return;
        }
        let Some(state) = self.group.workspace.clone() else {
            return;
        };
        self.group.connection_status(ui);
        if state.members.len() > 1 && !self.group.writable() {
            self.workspace_recovery(ui, &ctx);
        }
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("Workspace displays"));
            if ui
                .add_enabled(
                    self.group.writable(),
                    egui::Button::new(tr("Arrange displays…")),
                )
                .on_disabled_hover_text(tr("Reconnect the workspace to arrange displays."))
                .clicked()
            {
                self.group.layout_editor.open(&state);
            }
        });
        ui.weak(tr(
            "Choose where the pointer goes when it reaches a screen edge.",
        ));
        let mut settings = state.settings.clone();
        ui.add_enabled_ui(self.group.writable(), |ui| {
            ui.checkbox(
                &mut settings.edge,
                tr("Move between computers at the screen edge"),
            );
            ui.add_enabled_ui(settings.edge, |ui| {
                edge_settings(ui, &mut settings);
                if state.edge_paused {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(tr("Edge switching is paused"));
                        if ui.small_button(tr("Resume edge switching")).clicked() {
                            self.group_action(Action::EdgePause(false));
                        }
                    });
                }
            });
        });
        if settings != state.settings {
            self.group_action(Action::Settings {
                expected: state.revision,
                value: settings,
            });
        }
        ui.add_space(12.0);
        ui.separator();
        ui.add_space(12.0);
        egui::ComboBox::from_id_salt("settings-computer")
            .width(320.0)
            .selected_text(
                state
                    .members
                    .get(&self.group.selected)
                    .map(|member| member.node.name.as_str())
                    .unwrap_or("This PC"),
            )
            .show_ui(ui, |ui| {
                for member in state.members.values() {
                    ui.selectable_value(
                        &mut self.group.selected,
                        member.node.key.clone(),
                        &member.node.name,
                    );
                }
            });
        let Some(member) = state.members.get(&self.group.selected).cloned() else {
            return;
        };
        let local = member.node.key == self.public_key;
        self.settings_remote = !local;
        if !local {
            self.pair.remote = Some(member.node.clone());
            self.peer_key = member.node.key.clone();
        }
        ui.label(tr("Changes apply to the selected computer."));
        if !local && member.node.key != state.hub {
            if ui
                .add_enabled(
                    self.group.writable() && !self.group.monitor_busy(),
                    egui::Button::new(tr("Remove computer…")),
                )
                .clicked()
            {
                self.group.remove_confirmation = Some(member.node.key.clone());
            }
            if self.group.remove_confirmation.as_ref() == Some(&member.node.key) {
                ui.label(tr("This computer will need approval to join again."));
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            self.group.writable(),
                            egui::Button::new(tr("Remove computer")),
                        )
                        .clicked()
                    {
                        self.group.remove_confirmation = None;
                        self.group_action(Action::RemoveMember {
                            key: member.node.key.clone(),
                        });
                    }
                    if ui.button(tr("Cancel")).clicked() {
                        self.group.remove_confirmation = None;
                    }
                });
            }
        }
        ui.add_space(12.0);
        if ui.available_width() >= 740.0 {
            ui.columns(2, |columns| {
                self.group_application_settings(&mut columns[0], &member, local, &ctx);
                columns[0].add_space(12.0);
                self.group_device_settings(&mut columns[0], &member);
                self.group_update_settings(&mut columns[1], &member, local, &ctx);
                columns[1].add_space(12.0);
                self.group_monitor_settings(&mut columns[1], &member, local, &ctx);
            });
        } else {
            self.group_application_settings(ui, &member, local, &ctx);
            ui.add_space(12.0);
            self.group_update_settings(ui, &member, local, &ctx);
            ui.add_space(12.0);
            self.group_device_settings(ui, &member);
            ui.add_space(12.0);
            self.group_monitor_settings(ui, &member, local, &ctx);
        }
    }
    fn workspace_recovery(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.button(tr("Start a new workspace…")).clicked() {
            self.group.reset_confirmation = true;
        }
        if self.group.reset_confirmation {
            ui.label(tr("Desk Switch will quit. Open it again to start a new workspace with your local preferences. You will need to approve each computer again."));
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !self.update_action_busy() && !self.group.monitor_busy(),
                        egui::Button::new(tr("Create workspace and quit")),
                    )
                    .clicked()
                {
                    let result = crate::config::request_workspace_reset(&self.dir);
                    self.group.reset_confirmation = false;
                    if let Err(error) = result {
                        self.notice = Some((format!("{error:#}"), true));
                    } else {
                        self.action(WindowAction::Quit, ctx);
                    }
                }
                if ui.button(tr("Cancel")).clicked() {
                    self.group.reset_confirmation = false;
                }
            });
        }
    }

    pub(in crate::gui) fn group_layout_dialog(&mut self, ctx: &egui::Context) {
        let Some(state) = self.group.workspace.as_ref() else {
            self.group.layout_editor.close();
            return;
        };
        let apply = self.group.layout_editor.show(ctx, state);
        if self.group.layout_editor.take_workspace_request() {
            self.page = Page::Overview;
        }
        if let Some(apply) = apply {
            self.group_action(Action::SetLayout {
                expected: apply.expected,
                layout: apply.layout,
            });
        }
    }
}
