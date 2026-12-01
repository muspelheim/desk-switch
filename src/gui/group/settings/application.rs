//! Per-computer application preferences and updates.

use crate::{
    group::{model::Member, net::Action},
    gui::{
        Desktop, management,
        view::{THEMES, choice},
    },
    i18n::tr,
    workspace,
};
use eframe::egui;

impl Desktop {
    pub(super) fn group_application_settings(
        &mut self,
        ui: &mut egui::Ui,
        member: &Member,
        local: bool,
        ctx: &egui::Context,
    ) {
        let Some(management) = &member.node.management else {
            return;
        };
        let mut application = if local {
            self.local_application()
        } else {
            management.application.clone()
        };
        let before = application.clone();
        egui::Frame::group(ui.style())
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("Application"));
                if local
                    && ui
                        .checkbox(&mut self.prefs.reduced_motion, tr("Reduce motion"))
                        .changed()
                {
                    self.appearance_changed(ctx);
                }
                for (id, label, value, options) in [
                    (
                        "group-theme",
                        "Тема",
                        &mut application.theme,
                        THEMES.as_slice(),
                    ),
                    (
                        "group-language",
                        "Язык интерфейса",
                        &mut application.language,
                        crate::i18n::LANGUAGES.as_slice(),
                    ),
                ] {
                    ui.horizontal(|ui| {
                        let label_width = (ui.available_width() * 0.36).min(144.0);
                        ui.add_sized(
                            [label_width, 0.0],
                            egui::Label::new(tr(label))
                                .truncate()
                                .halign(egui::Align::Min),
                        );
                        choice(ui, id, value, options);
                    });
                }
                ui.checkbox(&mut application.autostart, tr("Start at login"));
                ui.checkbox(
                    &mut application.auto_connect,
                    tr("Connect the workspace at application startup"),
                );
                ui.checkbox(
                    &mut application.auto_update,
                    tr("Check for updates at startup"),
                );
                if member.node.diagnostics.platform == "windows" {
                    ui.checkbox(
                        &mut application.show_remote_cursor,
                        tr("Show the remote cursor on Windows"),
                    );
                }
                if ui.button(tr("VB-CABLE installers…")).clicked() {
                    self.cable_open = true;
                    self.cable_remote = !local;
                }
            });
        if application != before {
            if local {
                if let Err(error) = self.apply_application(&application, ctx) {
                    self.notice = Some((error.to_string(), true));
                }
            } else {
                self.group_action(Action::Manage {
                    target: member.node.key.clone(),
                    message: workspace::management::Message::SetApplication {
                        id: management::request_id(),
                        expected: before,
                        application,
                    },
                });
            }
        }
    }
    pub(super) fn group_update_settings(
        &mut self,
        ui: &mut egui::Ui,
        member: &Member,
        local: bool,
        ctx: &egui::Context,
    ) {
        let Some(management) = &member.node.management else {
            return;
        };
        egui::Frame::group(ui.style())
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("Updates"));
                ui.label(format!(
                    "{} {}",
                    tr("Installed version:"),
                    member
                        .node
                        .version
                        .as_ref()
                        .map(|version| version.app.as_str())
                        .unwrap_or("—")
                ));
                if management.update.failed {
                    ui.colored_label(ui.visuals().error_fg_color, tr(&management.update.status));
                } else {
                    ui.label(tr(&management.update.status));
                }
                if let Some(progress) = &management.update.progress {
                    ui.add(
                        egui::ProgressBar::new(
                            progress.downloaded as f32 / progress.total.max(1) as f32,
                        )
                        .show_percentage(),
                    );
                }
                if let Some(update) = self.remote_updates.get(&member.node.key) {
                    let (status, failed) = update.status();
                    ui.colored_label(
                        if failed { ui.visuals().error_fg_color } else { ui.visuals().text_color() },
                        tr(&status),
                    );
                }
                if !member.online {
                    ui.weak(tr("Offline"));
                }
                if management.update.prepared {
                    ui.label(tr("Update verified and ready to install."));
                }
                ui.weak(tr("Prepare updates to download them without restarting. Each computer installs independently."));
                let busy = self.update_target_busy(&member.node.key);
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(
                            member.online
                                && !busy
                                && !management.update.checking
                                && !management.update.installing,
                            egui::Button::new(tr("Check for updates")),
                        )
                        .clicked()
                    {
                        if local {
                            self.check_updates(ctx);
                        } else {
                            self.clear_remote_update_result(&member.node.key);
                            self.group_action(Action::Manage {
                                target: member.node.key.clone(),
                                message: workspace::management::Message::CheckUpdates {
                                    id: management::request_id(),
                                },
                            });
                        }
                    }
                    if ui
                        .add_enabled(
                            member.compatible()
                                && management.update.can_install()
                                && !management.update.prepared
                                && !busy,
                            egui::Button::new(tr("Prepare update")),
                        )
                        .clicked()
                        && let Some(version) = management.update.version.clone()
                    {
                        if local {
                            self.prepare_update(version, ctx);
                        } else {
                            self.group_action(Action::Manage {
                                target: member.node.key.clone(),
                                message: workspace::management::Message::PrepareUpdate {
                                    id: management::request_id(),
                                    version,
                                },
                            });
                        }
                    }
                    if ui
                        .add_enabled(
                            member.online
                                && management.update.can_install()
                                && !busy,
                            egui::Button::new(tr(if management.update.prepared {
                                "Install and restart"
                            } else {
                                "Download and install"
                            })),
                        )
                        .clicked()
                    {
                        self.install_selected_update(&member.node.key, ctx);
                    }
                });
            });
    }
}
