//! Pairing and overview for a desktop outside a shared workspace.

use super::{
    components::{badge, card, note, primary, subheading, title},
    theme::palette,
};
use crate::gui::Desktop;
use eframe::egui::{self, Align, RichText};

impl Desktop {
    pub(super) fn overview(&mut self, ui: &mut egui::Ui, viewport_height: f32) {
        // On short displays, make discovery and manual pairing the first section.
        if viewport_height >= 555.0 {
            title(
                ui,
                "Your computers. One workspace.",
                "Свяжите ПК один раз. Устройства и настройки согласуются автоматически.",
            );
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let changed = ui
                    .checkbox(
                        &mut self.prefs.discovery,
                        RichText::new(crate::i18n::tr("Доступен в сети")).strong(),
                    )
                    .changed();
                if changed {
                    self.discovery_error = None;
                    self.availability_changed(ui.ctx());
                }
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    badge(
                        ui,
                        if self.pair.synced {
                            "Пара подключена"
                        } else if self.pair.remote.is_some() {
                            "Синхронизация…"
                        } else if self.prefs.discovery {
                            "Ищем компьютеры…"
                        } else {
                            "Не в сети"
                        },
                        self.pair.synced,
                    );
                });
            });
        });
        ui.add_space(6.0);
        if let Some(request) = self.pair.request.clone() {
            card(ui, |ui| {
                subheading(
                    ui,
                    &format!(
                        "{} {}",
                        request.name,
                        crate::i18n::tr("хочет связать компьютеры")
                    ),
                );
                note(ui, &format!("Код подтверждения: {}", request.code));
                ui.horizontal(|ui| {
                    if primary(ui, "Принять").clicked() {
                        self.approve_pair(true);
                    }
                    if ui.button(crate::i18n::tr("Отклонить")).clicked() {
                        self.approve_pair(false);
                    }
                });
            });
        } else if let Some(request) = self.pair.outgoing.clone() {
            card(ui, |ui| {
                subheading(ui, "Подтвердите связь на другом ПК");
                ui.label(crate::i18n::tr(format!(
                    "Код подтверждения: {}",
                    request.code
                )));
                ui.spinner();
                if ui.button(crate::i18n::tr("Cancel connection")).clicked() {
                    self.cancel_pairing(ui.ctx());
                }
            });
        } else if self.pair.busy {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(crate::i18n::tr("Connecting to the other PC…"));
                });
                if ui.button(crate::i18n::tr("Cancel connection")).clicked() {
                    self.cancel_pairing(ui.ctx());
                }
            });
        }
        if self.pair.remote.is_some() {
            self.pair_controls(ui);
            ui.add_space(6.0);
            egui::CollapsingHeader::new(crate::i18n::tr("Sharing & volume"))
                .id_salt("pair-sharing-controls")
                .show(ui, |ui| self.routing(ui));
        } else {
            self.nearby_computers(ui);
        }
        ui.add_space(6.0);
        self.local_monitor(ui);
    }

    fn nearby_computers(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            subheading(ui, "Компьютеры рядом");
            if !self.prefs.discovery {
                note(
                    ui,
                    "Включите доступность в сети на обоих ПК, затем нажмите «Связать».",
                );
            } else if self.discovered.is_empty() {
                note(
                    ui,
                    "Ищем компьютеры… На втором ПК тоже включите доступность в сети.",
                );
            }
            if let Some(error) = &self.discovery_error {
                ui.colored_label(palette(ui).error, crate::i18n::tr(error));
                if ui.button(crate::i18n::tr("Повторить поиск")).clicked() {
                    self.discovery_error = None;
                    self.stop_pair();
                    self.availability_changed(ui.ctx());
                }
            }
            let peers = self.discovered.values().cloned().collect::<Vec<_>>();
            for peer in peers {
                ui.separator();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&peer.name).strong());
                        if peer.compatible() {
                            note(ui, "Готов к подключению");
                        } else if peer.manageable() {
                            note(ui, "Connect to manage settings and updates. Input and audio wait for matching versions.");
                        } else {
                            ui.colored_label(
                                palette(ui).error,
                                crate::i18n::tr(
                                    "Несовместимая версия — обновите этот или другой ПК",
                                ),
                            );
                        }
                        note(
                            ui,
                            &format!("Версия {} · протокол {}", peer.version, peer.protocol),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let already = self.peer_key.is_empty()
                            || peer.public_key.as_ref() == Some(&self.peer_key);
                        ui.add_enabled_ui(
                            peer.manageable() && !self.pair.busy && already,
                            |ui| {
                                if primary(ui, "Связать").clicked() {
                                    self.link_peer(&peer);
                                }
                            },
                        );
                    });
                });
            }
            ui.separator();
            egui::CollapsingHeader::new(crate::i18n::tr("Connect by IP address"))
                .show(ui, |ui| {
                    note(ui, "Use the other PC's IP, or IP:port. Network availability must be on at both PCs.");
                    let mut connect = false;
                    ui.horizontal(|ui| {
                        let edit = ui.add(egui::TextEdit::singleline(&mut self.prefs.workspace.manual_address)
                            .hint_text("192.168.1.20").char_limit(128).desired_width(260.0));
                        connect = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                        connect |= ui.add_enabled(self.prefs.discovery && !self.pair.busy,
                            egui::Button::new(crate::i18n::tr("Связать"))).clicked();
                    });
                    if connect && self.prefs.discovery && !self.pair.busy { self.link_address(); }
                    note(ui, "Different subnets need a route or VPN; discovery is optional for this connection.");
                });
            if !self.pair.status.is_empty() {
                ui.label(crate::i18n::tr(&self.pair.status));
            }
            if !self.peer_key.is_empty() {
                note(
                    ui,
                    &format!("Связанный ПК: {}", self.prefs.workspace.peer_name),
                );
                if ui.small_button(crate::i18n::tr("Разорвать пару")).clicked() {
                    self.forget_pair();
                }
            }
        });
    }
}
