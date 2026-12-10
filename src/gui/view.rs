//! Main desktop view and its navigation.

mod components;
mod device_icons;
mod diagnostics;
mod linked_pair;
mod overview;
mod pair_diagram;
mod peripherals;
mod routing;
mod settings;
mod theme;
mod updates;
mod workspace_model;

pub(super) use components::{choice, primary, primary_button};
pub(super) use device_icons::{DeviceIcon, attached_devices, device_checkbox, paint_device};
pub(super) use theme::{THEMES, contrast_color, motion, palette, peer_color, style};
pub(super) use workspace_model::WorkspaceVisual;

use super::{Desktop, Page};
use components::title;
use eframe::egui::{self, Align, RichText, Stroke, Vec2};

impl Desktop {
    pub(super) fn render(&mut self, root: &mut egui::Ui) {
        #[cfg(debug_assertions)]
        if self.preview_file_progress {
            self.file_progress.preview(root);
            return;
        }
        #[cfg(debug_assertions)]
        if self.preview_popup {
            self.quick_preview(root);
            return;
        }
        let ctx = root.ctx().clone();
        let margin = if root.available_height() < 760.0 {
            14
        } else {
            22
        };
        self.workspace_toolbar(root);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette(root).bg)
                    .inner_margin(egui::Margin::symmetric(20, margin)),
            )
            .show(root, |ui| {
                let viewport_height = ui.available_height();
                let scroll = egui::ScrollArea::vertical().auto_shrink([false, false]);
                #[cfg(debug_assertions)]
                let scroll = if self.preview.is_some() && ui.ctx().cumulative_pass_nr() < 3 {
                    scroll.vertical_scroll_offset(self.preview_scroll)
                } else {
                    scroll
                };
                scroll.show(ui, |ui| {
                    if self.quitting {
                        title(
                            ui,
                            "Завершаем работу",
                            "Возвращаем управление и останавливаем фоновые службы…",
                        );
                        ui.spinner();
                        return;
                    }
                    if self.group.workspace.is_some() {
                        self.group_overview(ui, viewport_height);
                    } else {
                        self.overview(ui, viewport_height);
                    }
                    if self.page == Page::Overview && self.notice.is_some() {
                        ui.add_space(10.0);
                        self.notice_banner(ui);
                    }
                });
            });
        if !self.quitting {
            #[cfg(feature = "android-remote")]
            self.mobile.confirmation(&ctx);
            if !self.group.layout_editor.is_open() && !self.transfers.is_open() {
                self.settings_windows(&ctx);
            }
            self.group_add_dialog(&ctx);
            self.group_layout_dialog(&ctx);
            self.transfer_window(&ctx);
            self.resource_window(&ctx);
        }
    }

    fn notice_banner(&mut self, ui: &mut egui::Ui) {
        let Some((message, error)) = self.notice.clone() else {
            return;
        };
        let colors = palette(ui);
        egui::Frame::new()
            .fill(colors.bg)
            .stroke(Stroke::new(
                1.0,
                if error { colors.error } else { colors.line },
            ))
            .corner_radius(8)
            .inner_margin(12)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.add(
                        egui::Label::new(RichText::new(crate::i18n::tr(message)).color(if error {
                            colors.error
                        } else {
                            colors.ink
                        }))
                        .wrap(),
                    );
                    if ui.small_button(crate::i18n::tr("Скрыть")).clicked() {
                        self.notice = None;
                    }
                });
            });
        ui.add_space(10.0);
    }

    fn workspace_toolbar(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        let logo_id = egui::Id::new("desk-switch-toolbar-logo");
        let logo =
            if let Some(logo) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(logo_id)) {
                logo
            } else {
                let image =
                    egui::ColorImage::from_rgba_unmultiplied([48, 48], &super::tray::icon_rgba(48));
                let logo = ctx.load_texture("Desk Switch", image, egui::TextureOptions::LINEAR);
                ctx.data_mut(|data| data.insert_temp(logo_id, logo.clone()));
                logo
            };
        egui::Panel::top("workspace-toolbar")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(palette(root).card)
                    .stroke(Stroke::new(1.0, palette(root).line))
                    .inner_margin(egui::Margin::symmetric(20, 10)),
            )
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.image((logo.id(), Vec2::splat(36.0)));
                    ui.label(RichText::new("Desk Switch").size(22.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let settings = ui.add_enabled(
                            !self.quitting,
                            egui::Button::new(crate::i18n::tr("Settings"))
                                .selected(self.page != Page::Overview)
                                .min_size(Vec2::new(0.0, 40.0)),
                        );
                        if settings.clicked() {
                            self.resource_panel.close();
                            self.group.add_open = false;
                            self.transfers.close();
                            self.page = Page::Application;
                        }
                        if self.group.workspace.is_some()
                            && ui
                                .add_enabled(
                                    !self.quitting,
                                    primary_button(
                                        ui,
                                        &format!("+ {}", crate::i18n::tr("Add a computer")),
                                    ),
                                )
                                .clicked()
                        {
                            self.transfers.close();
                            self.page = Page::Overview;
                            self.group.add_open = true;
                        }
                        self.transfer_toolbar(ui);
                    });
                });
            });
    }
}

#[cfg(all(test, any(windows, target_os = "linux")))]
#[path = "view_icons.rs"]
mod icon_raster_tests;
