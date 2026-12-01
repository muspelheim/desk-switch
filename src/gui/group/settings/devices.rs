//! Per-computer device and shared monitor settings.

use crate::{
    group::{model::Member, net::Action},
    gui::{Desktop, management, topology},
    i18n::tr,
    workspace,
};
use eframe::egui;

impl Desktop {
    pub(super) fn group_device_settings(&mut self, ui: &mut egui::Ui, member: &Member) {
        let mut preferences = member.preferences.clone();
        egui::Frame::group(ui.style())
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("Devices on this computer"));
                if !self.group.writable() {
                    ui.disable();
                }
                for (id, label, value, devices) in [
                    (
                        "member-keyboard",
                        "Keyboard",
                        &mut preferences.devices.keyboard,
                        &member.node.devices.keyboards,
                    ),
                    (
                        "member-mouse",
                        "Mouse",
                        &mut preferences.devices.mouse,
                        &member.node.devices.mice,
                    ),
                    (
                        "member-speaker",
                        "Headphones / speakers",
                        &mut preferences.devices.speaker,
                        &member.node.devices.speakers,
                    ),
                    (
                        "member-microphone",
                        "Microphone",
                        &mut preferences.devices.microphone,
                        &member.node.devices.microphones,
                    ),
                    (
                        "member-bridge",
                        "Virtual microphone",
                        &mut preferences.devices.microphone_bridge,
                        &member.node.devices.microphone_bridges,
                    ),
                ] {
                    ui.label(tr(label));
                    egui::ComboBox::from_id_salt(id)
                        .width(ui.available_width())
                        .selected_text(match value.as_deref() {
                            Some(id) => devices
                                .iter()
                                .find(|device| {
                                    device.id == id && topology::phone_id(&device.id).is_none()
                                })
                                .map(|device| device.name.clone())
                                .unwrap_or_else(|| tr("Unavailable")),
                            None => tr("Automatic"),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(value, None, tr("Automatic"));
                            for device in devices
                                .iter()
                                .filter(|device| topology::phone_id(&device.id).is_none())
                            {
                                ui.selectable_value(value, Some(device.id.clone()), &device.name);
                            }
                        });
                }
            });
        if preferences != member.preferences {
            self.group_action(Action::Member {
                key: member.node.key.clone(),
                expected: member.preferences.clone(),
                value: preferences,
            });
        }
    }
    pub(super) fn group_monitor_settings(
        &mut self,
        ui: &mut egui::Ui,
        member: &Member,
        local: bool,
        ctx: &egui::Context,
    ) {
        let mut monitor = member.node.monitor.clone();
        let mut read_monitor = false;
        egui::Frame::group(ui.style())
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.strong(tr("Shared monitor"));
                ui.checkbox(
                    &mut monitor.enabled,
                    tr("This computer uses the shared monitor"),
                );
                egui::ComboBox::from_id_salt("member-monitor")
                    .width(ui.available_width().min(480.0))
                    .selected_text(if monitor.name.is_empty() {
                        tr("Select a monitor")
                    } else {
                        monitor.name.clone()
                    })
                    .show_ui(ui, |ui| {
                        for display in &member.node.devices.displays {
                            if ui
                                .selectable_value(
                                    &mut monitor.id,
                                    display.id.clone(),
                                    &display.name,
                                )
                                .changed()
                            {
                                monitor.name = display.name.clone();
                                monitor.fingerprint = display.fingerprint.clone();
                                monitor.input = None;
                            }
                        }
                    });
                egui::ComboBox::from_id_salt("member-monitor-input")
                    .selected_text(
                        monitor
                            .input
                            .map(|input| match input {
                                15 => "DisplayPort".into(),
                                16 => "DisplayPort 2".into(),
                                17 => "HDMI 1".into(),
                                18 => "HDMI 2".into(),
                                3 => "DVI 1".into(),
                                other => format!("0x{other:02x}"),
                            })
                            .unwrap_or_else(|| tr("Choose this computer's port")),
                    )
                    .show_ui(ui, |ui| {
                        for (input, label) in [
                            (15, "DisplayPort"),
                            (16, "DisplayPort 2"),
                            (17, "HDMI 1"),
                            (18, "HDMI 2"),
                            (3, "DVI 1"),
                        ] {
                            ui.selectable_value(&mut monitor.input, Some(input), label);
                        }
                    });
                if ui
                    .add_enabled(
                        member.online && !monitor.id.is_empty(),
                        egui::Button::new(tr("Read the current input once")),
                    )
                    .clicked()
                {
                    read_monitor = true;
                }
            });
        let monitor_id = monitor.id.clone();
        if monitor != member.node.monitor {
            if local {
                self.prefs.workspace.monitor = monitor;
                let _ = self.prefs.save(&self.dir);
            } else {
                self.group_action(Action::Manage {
                    target: member.node.key.clone(),
                    message: workspace::management::Message::SetMonitor {
                        id: management::request_id(),
                        expected: member.node.monitor.clone(),
                        monitor,
                    },
                });
            }
        }
        if read_monitor {
            if local {
                if let Err(error) = self.start_monitor_read(&monitor_id, ctx) {
                    self.notice = Some((error.to_string(), true));
                }
            } else {
                self.group_action(Action::Manage {
                    target: member.node.key.clone(),
                    message: workspace::management::Message::ReadMonitor {
                        id: management::request_id(),
                        monitor: monitor_id,
                    },
                });
            }
        }
    }
}
