//! Settings and diagnostics windows and application preferences.

use super::components::{card, choice, note, subheading};
use super::theme::THEMES;
use eframe::egui::{self, Vec2};

#[cfg(target_os = "linux")]
use crate::gui::QueryKind;
use crate::gui::{Desktop, Page};

impl Desktop {
    pub(super) fn settings_windows(&mut self, ctx: &egui::Context) {
        let available = ctx.content_rect();
        let top_margin = (available.height() * 0.10).clamp(28.0, 64.0);
        let max_size =
            (available.size() - Vec2::new(48.0, top_margin + 48.0)).max(Vec2::new(160.0, 160.0));
        let size = Vec2::new(920.0, 780.0).min(max_size);
        let minimum = Vec2::new(560.0, 320.0).min(max_size);
        let position = egui::pos2(
            available.center().x - size.x * 0.5,
            available.top() + top_margin,
        );
        match self.page {
            Page::Application => {
                let mut open = true;
                egui::Window::new(crate::i18n::tr("Settings"))
                    .id(egui::Id::new("workspace-settings"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_pos(position)
                    .default_size(size)
                    .min_size(minimum)
                    .max_size(max_size)
                    .show(ctx, |ui| {
                        self.notice_banner(ui);
                        egui::ScrollArea::vertical()
                            .id_salt("workspace-settings-scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if self.group.workspace.is_some() || self.group.removed {
                                    self.group_settings(ui);
                                } else {
                                    self.application(ui);
                                }
                                ui.add_space(12.0);
                                #[cfg(feature = "android-remote")]
                                {
                                    #[cfg(debug_assertions)]
                                    let phone_section = ui.next_widget_position();
                                    let name = self.local_node().name;
                                    if self.mobile.show(
                                        ui,
                                        &self.dir,
                                        name,
                                        &mut self.prefs.phone_remote,
                                    ) {
                                        self.discovery.take();
                                        let _ = self.prefs.save(&self.dir);
                                    }
                                    #[cfg(debug_assertions)]
                                    if ctx
                                        .data_mut(|data| {
                                            data.remove_temp::<bool>(egui::Id::new(
                                                crate::gui::preview::SHOW_PHONE_SETTINGS,
                                            ))
                                        })
                                        .unwrap_or_default()
                                    {
                                        ui.scroll_to_rect_animation(
                                            egui::Rect::from_min_max(
                                                phone_section,
                                                ui.next_widget_position(),
                                            ),
                                            Some(egui::Align::Min),
                                            egui::style::ScrollAnimation::none(),
                                        );
                                    }
                                    ui.add_space(12.0);
                                }
                                ui.separator();
                                egui::CollapsingHeader::new(crate::i18n::tr("Advanced"))
                                    .id_salt("settings-advanced")
                                    .show(ui, |ui| {
                                        ui.horizontal_wrapped(|ui| {
                                            if ui.button(crate::i18n::tr("Diagnostics")).clicked() {
                                                self.page = Page::Diagnostics;
                                            }
                                            if self.group.workspace.is_some()
                                                && ui
                                                    .add_enabled(
                                                        self.group.selected == self.public_key,
                                                        egui::Button::new(crate::i18n::tr(
                                                            "Retry devices",
                                                        )),
                                                    )
                                                    .on_disabled_hover_text(crate::i18n::tr(
                                                        "Select this PC to retry its devices.",
                                                    ))
                                                    .clicked()
                                            {
                                                self.group.data.retry();
                                            }
                                        });
                                    });
                            });
                    });
                if !open {
                    self.page = Page::Overview;
                }
            }
            Page::Diagnostics => {
                let mut open = true;
                egui::Window::new(crate::i18n::tr("Diagnostics"))
                    .id(egui::Id::new("workspace-diagnostics"))
                    .open(&mut open)
                    .collapsible(false)
                    .default_pos(position)
                    .default_size(size)
                    .min_size(minimum)
                    .max_size(max_size)
                    .show(ctx, |ui| {
                        self.notice_banner(ui);
                        egui::ScrollArea::vertical()
                            .id_salt("workspace-diagnostics-scroll")
                            .auto_shrink([false, false])
                            .show(ui, |ui| self.diagnostics(ui));
                    });
                if !open {
                    self.page = Page::Application;
                }
            }
            Page::Overview => {}
        }
    }

    fn application(&mut self, ui: &mut egui::Ui) {
        note(
            ui,
            "Manage both PCs, their application settings and signed updates.",
        );
        ui.add_space(12.0);
        self.update_settings(ui);
        self.application_settings(ui);
        #[cfg(target_os = "linux")]
        self.linux_tray.show(ui);
        self.device_settings(ui);
        #[cfg(target_os = "linux")]
        card(ui, |ui| {
            subheading(ui, "Keyboard and mouse permissions");
            note(
                ui,
                "Approve once to remember access to the selected devices after USB reconnection and restart. Devices without a serial number are remembered by model and input interface.",
            );
            if ui
                .add_enabled(
                    self.query.is_none() && !self.input_permission_paths().is_empty(),
                    egui::Button::new(crate::i18n::tr("Remember keyboard and mouse access")),
                )
                .clicked()
            {
                self.scan(QueryKind::InputAccess);
            }
            note(
                ui,
                "Enable native input to use a phone or share keyboard and mouse without the Wayland connection dialog. Screen edges that position the pointer still use Wayland. An administrator grants this desktop account permission to send virtual keyboard and mouse input.",
            );
            if ui
                .add_enabled(
                    self.query.is_none(),
                    egui::Button::new(crate::i18n::tr("Enable native keyboard and mouse")),
                )
                .clicked()
            {
                self.scan(QueryKind::NativeInputAccess);
            }
        });
    }

    pub(super) fn settings_peer_name(&self) -> String {
        self.pair
            .remote
            .as_ref()
            .or(self.pair.last_remote.as_ref())
            .map(|node| node.name.clone())
            .or_else(|| {
                (!self.prefs.workspace.peer_name.is_empty())
                    .then(|| self.prefs.workspace.peer_name.clone())
            })
            .unwrap_or_else(|| crate::i18n::tr("Other PC"))
    }

    pub(in crate::gui) fn motion_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let tr = crate::i18n::tr;
        let launch = ui.checkbox(
            &mut self.prefs.show_splash_on_launch,
            tr("Show splash screen on launch"),
        );
        let tray = ui.checkbox(
            &mut self.prefs.show_splash_from_tray,
            tr("Show splash screen when opening from tray"),
        );
        let motion = ui.checkbox(&mut self.prefs.reduced_motion, tr("Reduce motion"));
        if launch.changed() || tray.changed() || motion.changed() {
            self.appearance_changed(ctx);
        }
    }

    fn application_settings(&mut self, ui: &mut egui::Ui) {
        let peer_name = self.settings_peer_name();
        let peer = self
            .pair
            .remote
            .as_ref()
            .and_then(|node| node.management.as_ref())
            .cloned();
        card(ui, |ui| {
            subheading(ui, "Application settings");
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.settings_remote, false, crate::i18n::tr("This PC"));
                ui.add_enabled_ui(!self.peer_key.is_empty(), |ui| {
                    ui.selectable_value(&mut self.settings_remote, true, &peer_name);
                });
            });
            let windows = if self.settings_remote {
                self.pair
                    .remote
                    .as_ref()
                    .is_some_and(|node| node.diagnostics.platform == "windows")
            } else {
                cfg!(windows)
            };
            let application = if self.settings_remote {
                self.management_pending
                    .as_ref()
                    .and_then(|pending| pending.application.clone())
                    .or_else(|| peer.as_ref().map(|state| state.application.clone()))
            } else {
                Some(self.local_application())
            };
            let Some(mut application) = application else {
                note(
                    ui,
                    "Reconnect the other PC to edit its application settings.",
                );
                return;
            };
            let before = application.clone();
            let enabled = !self.settings_remote || self.management_pending.is_none();
            ui.add_enabled_ui(enabled, |ui| {
                ui.label(crate::i18n::tr("Тема"));
                choice(
                    ui,
                    "managed-theme",
                    &mut application.theme,
                    &THEMES,
                );
                ui.label(crate::i18n::tr("Язык интерфейса"));
                choice(
                    ui,
                    "managed-language",
                    &mut application.language,
                    &crate::i18n::LANGUAGES,
                );
                if !self.settings_remote {
                    let ctx = ui.ctx().clone();
                    self.motion_settings(ui, &ctx);
                }
                ui.checkbox(
                    &mut application.autostart,
                    crate::i18n::tr("Запускать Desk Switch в трее при входе в систему"),
                );
                ui.checkbox(
                    &mut application.auto_connect,
                    crate::i18n::tr("Подключать настроенную пару при запуске приложения"),
                );
                ui.checkbox(
                    &mut application.auto_update,
                    crate::i18n::tr("Проверять и скачивать обновления автоматически"),
                );
                if windows {
                    ui.checkbox(&mut application.show_remote_cursor, crate::i18n::tr("Show the remote cursor on Windows"));
                    note(ui, "Adds a pointer only when Windows hides its native cursor while receiving the other PC's mouse. Turn it off to use only the native Windows cursor.");
                }
            });
            if self.settings_remote && self.management_pending.is_some() {
                note(ui, "Waiting for the other PC to save the change…");
            } else {
                note(
                    ui,
                    "Changes are saved on the selected PC. Shared device settings apply to the pair.",
                );
            }
            ui.separator();
            if ui.button(crate::i18n::tr("VB-CABLE installers…")).clicked() {
                self.cable_open = true;
                self.cable_remote = self.settings_remote;
            }
            if application != before {
                self.request_application(application, ui.ctx());
            }
        });
    }
}
