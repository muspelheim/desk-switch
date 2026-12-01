//! Peripheral selection settings and virtual microphone installation.

use super::{
    components::{card, note, subheading},
    theme::palette,
};
use crate::gui::Desktop;
use eframe::egui;

fn device_picker(
    ui: &mut egui::Ui,
    salt: &str,
    label: &str,
    choice: &mut Option<String>,
    devices: &[crate::audio::AudioDevice],
    automatic_name: Option<&str>,
) {
    let devices = devices
        .iter()
        .filter(|device| crate::gui::topology::phone_id(&device.id).is_none())
        .collect::<Vec<_>>();
    ui.horizontal(|ui| {
        ui.label(crate::i18n::tr(label));
        let caption = choice
            .as_ref()
            .map(|id| {
                devices
                    .iter()
                    .find(|d| &d.id == id)
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| crate::i18n::tr("Selected device unavailable"))
            })
            .unwrap_or_else(|| {
                let automatic = crate::i18n::tr("Автоматически");
                automatic_name
                    .map(str::to_owned)
                    .or_else(|| {
                        devices
                            .iter()
                            .find(|d| d.default)
                            .or_else(|| (devices.len() == 1).then(|| &devices[0]))
                            .map(|d| d.name.clone())
                    })
                    .map(|name| format!("{automatic} · {name}"))
                    .unwrap_or(automatic)
            });
        egui::ComboBox::from_id_salt(salt)
            .width(320.0)
            .selected_text(caption)
            .show_ui(ui, |ui| {
                ui.selectable_value(choice, None, crate::i18n::tr("Автоматически"));
                for device in &devices {
                    ui.selectable_value(choice, Some(device.id.clone()), &device.name);
                }
            });
    });
}

impl Desktop {
    pub(super) fn device_settings(&mut self, ui: &mut egui::Ui) {
        let local = self.local_node();
        let mut nodes = vec![local.clone()];
        if let Some(remote) = &self.pair.remote {
            nodes.push(remote.clone());
        }
        let before = self.prefs.workspace.shared.devices.clone();
        card(ui, |ui| {
            subheading(ui, "Device selection");
            note(
                ui,
                "Auto is enough for most setups. Device choices synchronize between both PCs.",
            );
            if !self.prefs.discovery {
                note(ui, "Turn on network availability to detect devices.");
            }
            for node in nodes {
                if node.key.is_empty() {
                    continue;
                }
                egui::CollapsingHeader::new(&node.name).id_salt((&node.key,"devices")).default_open(node.key == local.key).show(ui, |ui| {
                    let mut choices = self.prefs.workspace.shared.devices_for(&node.key);
                    let original = choices.clone();
                    let can_change = self.pair.remote.as_ref().is_none_or(|r| crate::workspace::Plan::can_disable(&local,r,true)
                        && crate::workspace::Plan::can_disable(&local,r,false) && !crate::workspace::Plan::input_in_use(&local,r));
                    ui.add_enabled_ui(can_change && node.devices.individual_input, |ui| {
                        device_picker(ui, &format!("{}-keyboard",node.key), "Клавиатура", &mut choices.keyboard, &node.devices.keyboards, None);
                        device_picker(ui, &format!("{}-mouse",node.key), "Мышь", &mut choices.mouse, &node.devices.mice, None);
                    });
                    if !can_change { note(ui, "Return control before changing shared input devices."); }
                    if !node.devices.individual_input { note(ui, "Windows shares all attached keyboards and mice as a group."); }
                    device_picker(ui, &format!("{}-speaker",node.key), "Shared speaker / headphones", &mut choices.speaker, &node.devices.speakers, None);
                    note(ui, "This output receives the other PC's audio. Local apps must use the same output to hear both PCs.");
                    let microphone_before = choices.microphone.clone();
                    let automatic_mic = self.prefs.workspace.shared.microphone_binding.as_ref().filter(|b| b.computer == node.key)
                        .map(|binding| node.devices.microphones.iter().find(|d| d.id == binding.device)
                            .map(|d| d.name.clone()).unwrap_or_else(|| crate::i18n::tr("Selected device unavailable")));
                    device_picker(ui, &format!("{}-microphone",node.key), "Microphone", &mut choices.microphone, &node.devices.microphones, automatic_mic.as_deref());
                    if !node.devices.individual_input {
                        device_picker(ui, &format!("{}-bridge",node.key), "Virtual microphone input", &mut choices.microphone_bridge, &node.devices.microphone_bridges, None);
                    }
                    if microphone_before != choices.microphone
                        && self.prefs.workspace.shared.microphone_binding.as_ref().is_some_and(|b| b.computer == node.key) {
                        self.prefs.workspace.shared.microphone_binding = None;
                    }
                    if node.hardware.known && !node.devices.individual_input && node.devices.microphone_bridges.is_empty() {
                        note(ui, "Receiving a microphone on Windows needs a virtual cable. Install VB-CABLE, then select CABLE Output in your calling app.");
                        if ui.button(crate::i18n::tr("VB-CABLE installers…")).clicked() { self.cable_open = true; self.cable_remote = node.key != local.key; }
                    }
                    if !node.devices.individual_input && node.devices.microphone_bridges.iter().any(|d| d.default) {
                        note(ui, "Keep your regular headphones as the Windows output; select CABLE Output only as the calling app's microphone.");
                    }
                    if choices != original { self.prefs.workspace.shared.devices.insert(node.key.clone(), choices); }
                });
            }
            note(
                ui,
                "A missing selected device pauses sharing; another microphone is never opened automatically.",
            );
        });
        if before != self.prefs.workspace.shared.devices {
            self.shared_changed();
        }
    }

    pub(in crate::gui) fn cable_dialog(&mut self, ctx: &egui::Context) {
        if !self.cable_open {
            return;
        }
        let mut open = self.cable_open;
        egui::Window::new(crate::i18n::tr("VB-CABLE installers"))
            .open(&mut open).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).collapsible(false).resizable(false).default_width(500.0)
            .show(ctx, |ui| {
                note(ui, "VB-CABLE by VB-Audio Software is donationware. Get the latest installer from the official website, or extract the saved original archive without an internet connection.");
                ui.horizontal_wrapped(|ui| {
                    ui.hyperlink_to(crate::i18n::tr("Download from VB-Audio"), crate::cable::WEBSITE);
                    ui.hyperlink_to(crate::i18n::tr("Support VB-Audio"), crate::cable::DONATE);
                });
                ui.separator();
                let busy = self.cable_job.is_some() || self.management_pending.as_ref().is_some_and(|p| p.cable);
                ui.add_enabled_ui(!busy, |ui| {
                    ui.horizontal(|ui| {
                        for platform in [crate::cable::Platform::Windows, crate::cable::Platform::MacOS] {
                            ui.selectable_value(&mut self.cable_platform, platform, platform.label());
                        }
                    });
                    note(ui, self.cable_platform.archive());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(crate::i18n::tr("Computer:"));
                        ui.selectable_value(&mut self.cable_remote, false, crate::i18n::tr("This PC"));
                        ui.add_enabled_ui(self.pair.remote.as_ref().is_some_and(|node| node.management.is_some()), |ui| {
                            let name = self.settings_peer_name();
                            ui.selectable_value(&mut self.cable_remote, true, name);
                        });
                    });
                    let platform = if self.cable_remote { self.pair.remote.as_ref().map(|node| node.diagnostics.platform.as_str()).unwrap_or("") } else { std::env::consts::OS };
                    let can_run = self.cable_platform.can_run_on(platform);
                    let online = !self.cable_remote || self.group.workspace.as_ref().is_none_or(|state| state.members.get(&self.peer_key).is_some_and(|member| member.online));
                    ui.horizontal_wrapped(|ui| {
                        if ui.add_enabled(can_run && online, egui::Button::new(crate::i18n::tr("Run official installer"))).clicked() { self.install_cable(ctx); }
                        if ui.button(crate::i18n::tr("Extract saved installer")).clicked() { self.extract_cable(ctx); }
                    });
                    if !can_run { note(ui, "Choose the matching Windows or macOS archive to run an installer on the selected computer. Ubuntu provides its virtual microphone without VB-CABLE."); }
                    note(ui, "Opens the official standalone installer on the selected computer. Approve the operating system prompt and complete its steps. Opening the installer does not confirm installation.");
                });
                if busy { note(ui, "Preparing the installer on the selected computer…"); }
                if self.cable_remote_done { note(ui, "The request completed on the other computer. For installation, finish the official installer there; extraction alone does not install the driver."); }
                if let Some(result) = &self.cable_result {
                    match result {
                        Ok(path) => {
                            ui.label(path.display().to_string());
                            if ui.button(crate::i18n::tr("Open folder")).clicked()
                                && let Err(error) = crate::cable::open_folder(path) { self.notice = Some((error.to_string(), true)); }
                        },
                        Err(error) => { ui.colored_label(palette(ui).error, crate::i18n::tr(error)); }
                    }
                }
                note(ui, "Original files are saved in Downloads / Desk Switch and remain available for manual installation. Follow the included readme; a computer restart may be required.");
            });
        self.cable_open = open;
    }
}
