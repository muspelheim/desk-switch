//! Summarizes reported workspace service health for troubleshooting.

use crate::{
    group::model::{self, Workspace},
    gui::Desktop,
    i18n::tr,
    workspace::Node,
};
use eframe::egui::{self, RichText};

fn shared_diagnostics(state: &Workspace, own: &str, local: &Node) -> String {
    use std::fmt::Write;
    let mut report = format!(
        "Desk Switch {} / protocol {}\nWorkspace protocol: {}\n",
        crate::compatibility::VERSION,
        crate::compatibility::PROTOCOL,
        model::PROTOCOL,
    );
    for (index, (key, member)) in state.members.iter().enumerate() {
        let node = if key == own { local } else { &member.node };
        let platform = match node.diagnostics.platform.as_str() {
            "windows" => "Windows",
            "linux" => "Ubuntu",
            "macos" => "macOS",
            _ => "Unknown",
        };
        let version = node
            .version
            .as_ref()
            .and_then(|version| semver::Version::parse(&version.app).ok())
            .map(|version| format!("{}.{}.{}", version.major, version.minor, version.patch))
            .unwrap_or_else(|| "unknown".into());
        let _ = writeln!(
            report,
            "Computer {} ({platform}, {version}): online={}, input error={}, audio error={}, microphone error={}, monitor error={}",
            index + 1,
            member.online,
            node.input_error.is_some(),
            node.audio_error.is_some(),
            node.microphone_error.is_some(),
            node.monitor_error.is_some(),
        );
    }
    report
}

impl Desktop {
    pub(in crate::gui) fn group_diagnostics(&self, ui: &mut egui::Ui) {
        let Some(state) = &self.group.workspace else {
            return;
        };
        let mut local = self.local_node();
        self.group.data.report(&mut local);
        self.group.report_network(&mut local);
        self.report_group_monitor_history(&mut local);
        local.monitor_error = self.group.monitor_error.clone();
        if let Some(error) = &self.group.data.error {
            local.diagnostics.line("Workspace", error);
        }
        if let Some(error) = self
            .group
            .clipboard
            .as_ref()
            .and_then(|value| value.status())
        {
            local.diagnostics.line("Clipboard", &error);
        }

        ui.weak(tr(
            "Recent service messages from every computer in this workspace.",
        ));
        ui.add_space(12.0);
        if ui.button(tr("Copy diagnostics")).clicked() {
            ui.ctx()
                .copy_text(shared_diagnostics(state, &self.public_key, &local));
        }
        if ui.button(tr("Copy full diagnostics")).clicked() {
            // Workspace and Node contain public connection/settings state, never
            // the private identity. Refresh local worker output at copy time.
            let mut snapshot = state.clone();
            if let Some(member) = snapshot.members.get_mut(&self.public_key) {
                member.node = local.clone();
            }
            let report = format!(
                "Desk Switch {} / protocol {}\nWorkspace protocol: {}\nLocal computer: {}\nCurrent message: {}\n{}\n",
                crate::compatibility::VERSION,
                crate::compatibility::PROTOCOL,
                model::PROTOCOL,
                self.public_key,
                self.notice
                    .as_ref()
                    .map(|(message, _)| message.as_str())
                    .unwrap_or(""),
                serde_json::to_string_pretty(&snapshot).unwrap_or_default()
            );
            ui.ctx().copy_text(report);
        }
        ui.weak(tr(
            "Full diagnostics include computer names, network addresses, settings and recent logs.",
        ));
        ui.add_space(12.0);

        for (key, member) in &state.members {
            let is_local = key == &self.public_key;
            let node = if is_local { &local } else { &member.node };
            let errors = [
                ("Keyboard & mouse", &node.input_error),
                ("Shared monitor", &node.monitor_error),
                ("Sound", &node.audio_error),
                ("Microphone", &node.microphone_error),
            ];
            let has_errors = errors.iter().any(|(_, error)| error.is_some());
            let platform = match node.diagnostics.platform.as_str() {
                "windows" => "Windows",
                "linux" => "Ubuntu",
                "macos" => "macOS",
                _ => "—",
            };
            let version = node
                .version
                .as_ref()
                .map(|value| value.app.as_str())
                .unwrap_or("—");
            let header = format!(
                "{} · {platform} · {version} · {}",
                node.name,
                tr(if member.online {
                    "Connected"
                } else {
                    "Offline"
                })
            );
            egui::Frame::group(ui.style())
                .fill(ui.visuals().window_fill())
                .corner_radius(12)
                .inner_margin(16)
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    egui::CollapsingHeader::new(header)
                        .id_salt(("group-computer-diagnostics", key))
                        .default_open(is_local || has_errors)
                        .show(ui, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if is_local {
                                    ui.weak(tr("This PC"));
                                }
                                if let Some(version) = &node.version {
                                    ui.weak(format!("{} {}", tr("Protocol:"), version.protocol));
                                }
                            });
                            if !member.online {
                                ui.weak(tr("Offline: showing the last received diagnostics."));
                            }
                            for (name, error) in errors {
                                if let Some(error) = error {
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        format!("{}: {}", tr(name), tr(error)),
                                    );
                                }
                            }
                            if node.diagnostics.logs.is_empty() {
                                ui.weak(tr("No recent service messages."));
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt(("group-computer-service-logs", key))
                                    .max_height(230.0)
                                    .stick_to_bottom(true)
                                    .show(ui, |ui| {
                                        for line in &node.diagnostics.logs {
                                            ui.label(
                                                RichText::new(tr(line)).monospace().size(12.0),
                                            );
                                        }
                                    });
                            }
                        });
                });
            ui.add_space(8.0);
        }
    }
}
