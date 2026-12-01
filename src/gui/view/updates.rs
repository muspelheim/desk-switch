//! Desktop controls for checking and installing signed updates.

use super::{
    components::{card, note, subheading},
    theme::palette,
};
use crate::gui::Desktop;
use eframe::egui::{self, RichText};

fn update_row(
    ui: &mut egui::Ui,
    name: &str,
    version: Option<&crate::compatibility::Version>,
    update: &crate::workspace::management::Update,
    enabled: bool,
) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(name).strong());
        if let Some(version) = version {
            note(
                ui,
                &format!("Version {} · protocol {}", version.app, version.protocol),
            );
        }
    });
    let status = if update.status.is_empty() {
        "Check for updates to see the latest signed version."
    } else {
        &update.status
    };
    if update.failed {
        ui.colored_label(palette(ui).error, crate::i18n::tr(status));
    } else {
        ui.label(crate::i18n::tr(status));
    }
    if let Some(progress) = &update.progress {
        let fraction = progress.downloaded as f32 / progress.total.max(1) as f32;
        ui.add(egui::ProgressBar::new(fraction).show_percentage());
    }
    ui.horizontal(|ui| {
        let clicked = ui
            .add_enabled(
                enabled && update.can_install(),
                egui::Button::new(crate::i18n::tr("Update & restart")),
            )
            .on_disabled_hover_text(crate::i18n::tr(if !enabled {
                "Reconnect the PC and wait for its current operation to finish."
            } else {
                "This PC needs a newer verified installer before it can update."
            }))
            .clicked();
        if update.checking || update.installing {
            ui.spinner();
        }
        clicked
    })
    .inner
}

impl Desktop {
    pub(super) fn update_settings(&mut self, ui: &mut egui::Ui) {
        let local = self.local_management().update;
        let remote = self
            .pair
            .remote
            .as_ref()
            .or(self.pair.last_remote.as_ref())
            .cloned();
        let connected = self.pair.remote.is_some();
        let busy = self.update_action_busy();
        let peer_busy =
            self.update_target_busy(&self.peer_key) || self.management_pending.is_some();
        let peer_name = self.settings_peer_name();
        let mut check = false;
        let mut install_local = false;
        let mut install_remote = false;
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                subheading(ui, "Обновления");
                check = ui
                    .add_enabled(
                        !busy || connected && !peer_busy,
                        egui::Button::new(crate::i18n::tr("Проверить обновления")),
                    )
                    .clicked();
            });
            note(
                ui,
                "Check both linked PCs here. Each PC downloads and verifies its own installer.",
            );
            ui.separator();
            install_local = update_row(
                ui,
                &crate::i18n::tr("This PC"),
                Some(&crate::compatibility::Version::current()),
                &local,
                !busy,
            );
            if let Some(remote) = &remote {
                ui.separator();
                let mut update = remote
                    .management
                    .as_ref()
                    .map(|state| state.update.clone())
                    .unwrap_or_default();
                if let Some(operation) = self.remote_updates.get(&remote.key) {
                    let (status, failed) = operation.status();
                    update.status = status;
                    update.failed = failed;
                } else if !connected {
                    update.status =
                        "The other PC is disconnected. Reconnect it to manage updates.".into();
                }
                install_remote = update_row(
                    ui,
                    &peer_name,
                    remote.version.as_ref(),
                    &update,
                    connected && remote.management.is_some() && !peer_busy,
                );
                if remote.management.is_none() {
                    note(
                        ui,
                        "Install a version with remote management on both PCs once to manage future updates from either computer.",
                    );
                }
            } else if !self.peer_key.is_empty() {
                ui.separator();
                subheading(ui, &peer_name);
                if let Some(found) = self
                    .discovered
                    .values()
                    .find(|peer| peer.public_key.as_deref() == Some(&self.peer_key))
                {
                    note(ui, &format!("Discovered version: {}", found.version));
                    if !found.manageable() {
                        note(
                            ui,
                            "Install a version with remote management on both PCs once to manage future updates from either computer.",
                        );
                        ui.hyperlink_to(
                            crate::i18n::tr("Download the current version for the other PC"),
                            "https://github.com/siarheisinelnikau/desk-switch/releases",
                        );
                    } else {
                        note(ui, "Reconnect the other PC to check and update it here.");
                    }
                } else {
                    note(ui, "Reconnect the other PC to check and update it here.");
                }
            }
            if let Some(error) = &self.last_version_error {
                ui.colored_label(palette(ui).error, crate::i18n::tr(error));
                note(
                    ui,
                    "Settings and updates remain available while input and audio wait for matching versions.",
                );
            }
            note(
                ui,
                "The installed Ubuntu edition updates without a password prompt. Updating only the other PC keeps this one running.",
            );
        });
        if check {
            if !busy {
                self.check_updates(ui.ctx());
            }
            if connected
                && !peer_busy
                && remote
                    .as_ref()
                    .is_some_and(|node| node.management.is_some())
            {
                self.check_remote_updates(ui.ctx());
            }
        }
        if install_local {
            self.install_update(ui.ctx());
        }
        if install_remote {
            self.start_remote_update();
        }
    }
}
