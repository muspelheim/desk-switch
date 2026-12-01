//! Local and paired computer diagnostics.

use super::components::{card, note, subheading};
use crate::gui::Desktop;
use eframe::egui::{self, RichText};

impl Desktop {
    pub(super) fn diagnostics(&mut self, ui: &mut egui::Ui) {
        if self.group.workspace.is_some() {
            self.group_diagnostics(ui);
            return;
        }
        note(ui, "Состояние служб и последние сообщения.");
        ui.add_space(12.0);
        if ui.button(crate::i18n::tr("Copy diagnostics")).clicked() {
            let mut report = format!("Desk Switch {} / protocol {}\nPair synchronized: {}\n{}\n",
                crate::compatibility::VERSION, crate::compatibility::PROTOCOL, self.pair.synced,
                serde_json::to_string_pretty(&serde_json::json!({"local":self.local_node(),"remote":self.pair.remote.as_ref().or(self.pair.last_remote.as_ref()),"peer_connected":self.pair.remote.is_some(),"pair_status":self.pair.status})).unwrap_or_default());
            for (name, worker) in [
                ("Input", &self.input),
                ("Monitor", &self.monitor),
                ("Audio", &self.audio),
                ("Microphone", &self.microphone),
            ] {
                report.push_str(&format!("\n{name}:\n"));
                if let Some(worker) = worker {
                    for line in &worker.logs {
                        report.push_str(line);
                        report.push('\n');
                    }
                }
            }
            ui.ctx().copy_text(report);
        }
        card(ui, |ui| {
            subheading(ui, "Diagnostics from the other PC");
            if let Some(remote) = self.pair.remote.as_ref().or(self.pair.last_remote.as_ref()) {
                note(ui, &remote.name);
                if self.pair.remote.is_none() {
                    note(ui, "Offline: showing the last received diagnostics.");
                }
                egui::ScrollArea::vertical()
                    .id_salt("remote-diagnostics")
                    .max_height(230.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &remote.diagnostics.logs {
                            ui.label(crate::i18n::ui_text(
                                RichText::new(crate::i18n::tr(line)).monospace().size(12.0),
                            ));
                        }
                    });
            } else {
                note(
                    ui,
                    "Reconnect the linked PC to receive its latest diagnostics.",
                );
            }
            note(
                ui,
                "The report includes recent service logs from both linked PCs. Logs travel only over the encrypted paired connection.",
            );
        });
        card(ui, |ui| {
            subheading(ui, "Профиль этого компьютера");
            ui.label(crate::i18n::ui_text(
                RichText::new(crate::i18n::tr(self.dir.display().to_string()))
                    .monospace()
                    .size(12.0),
            ));
            if let Some(error) = &self.tray_error {
                note(ui, &format!("Системный трей недоступен: {error}"));
            }
            if !self
                .tray
                .as_ref()
                .is_some_and(crate::gui::tray::Tray::available)
            {
                note(
                    ui,
                    "Для трея в GNOME нужен индикатор AppIndicator/StatusNotifier. Окно остаётся доступным без него.",
                );
            }
            #[cfg(target_os = "linux")]
            note(
                ui,
                "Wayland: RemoteDesktop v2 + EIS. Монитор: ddcutil и доступ к I²C. Звук: PipeWire и WirePlumber.",
            );
        });
        for (name, worker) in [
            ("Ввод и монитор", &self.input),
            ("Общий монитор", &self.monitor),
            ("Звук", &self.audio),
            ("Shared microphone", &self.microphone),
        ] {
            card(ui, |ui| {
                subheading(ui, name);
                let Some(worker) = worker else {
                    note(ui, "Служба ещё не запускалась.");
                    return;
                };
                note(
                    ui,
                    if worker.running() {
                        "Работает"
                    } else {
                        "Остановлена"
                    },
                );
                egui::ScrollArea::vertical()
                    .id_salt(name)
                    .max_height(230.0)
                    .stick_to_bottom(true)
                    .show(ui, |ui| {
                        for line in &worker.logs {
                            ui.label(crate::i18n::ui_text(
                                RichText::new(crate::i18n::tr(line)).monospace().size(12.0),
                            ));
                        }
                    });
            });
        }
    }
}
