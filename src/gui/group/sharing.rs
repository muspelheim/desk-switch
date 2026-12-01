//! Workspace sharing and volume controls.

use crate::{
    group::{
        model::{self, Member, Workspace},
        net::Action,
    },
    gui::{Desktop, Page, view},
    i18n::tr,
    workspace::Selection,
};
use eframe::egui::{self, RichText};

impl Desktop {
    pub(super) fn group_sharing_controls(
        &mut self,
        ui: &mut egui::Ui,
        state: &Workspace,
        members: &[&Member],
    ) {
        egui::CollapsingHeader::new(tr("Sharing & volume"))
            .id_salt("workspace-sharing-controls")
            .show(ui, |ui| {
                let visual = view::WorkspaceVisual::from_workspace(state);
                let plan = state.plan();
                ui.spacing_mut().item_spacing.y = 8.0;
                ui.strong(tr("Shared devices"));
                let mut settings = state.settings.clone();
                let previous = settings.microphone.clone();
                let status = self
                    .group
                    .clipboard
                    .as_ref()
                    .and_then(|clipboard| clipboard.status());
                let mut arrange = false;
                let layout_supported = self.group.writable();
                if !layout_supported {
                    ui.disable();
                }
                if ui.available_width() >= 700.0 {
                    ui.columns(2, |columns| {
                        arrange = sharing_toggles(
                            &mut columns[0],
                            &mut settings,
                            status.as_deref(),
                            &visual,
                            layout_supported,
                        );
                        sharing_sources(&mut columns[1], &mut settings, state);
                    });
                } else {
                    arrange = sharing_toggles(
                        ui,
                        &mut settings,
                        status.as_deref(),
                        &visual,
                        layout_supported,
                    );
                    sharing_sources(ui, &mut settings, state);
                }
                if arrange {
                    self.group.add_open = false;
                    self.page = Page::Application;
                    self.group.layout_editor.open(state);
                }
                if settings.microphone != previous {
                    settings.microphone_binding = None;
                }
                if settings != state.settings {
                    self.group_action(Action::Settings {
                        expected: state.revision,
                        value: settings,
                    });
                }
                ui.separator();
                for (index, member) in members.iter().enumerate() {
                    let system = plan.audio.as_ref() == Some(&member.node.key);
                    let mut preferences = member.preferences.clone();
                    let mut level = if system {
                        member
                            .native_output
                            .or(preferences.output)
                            .unwrap_or_default()
                    } else {
                        preferences.audio
                    };
                    let before = level;
                    ui.horizontal(|ui| {
                        ui.add_sized(
                            [150.0, 20.0],
                            egui::Label::new(RichText::new(&member.node.name).color(
                                view::contrast_color(
                                    view::peer_color(index),
                                    ui.visuals().dark_mode,
                                ),
                            )),
                        );
                        ui.add(egui::Slider::new(&mut level.volume, 0..=100).suffix(" %"));
                        ui.checkbox(&mut level.muted, tr("Mute"));
                        ui.weak(tr(if system {
                            "System volume"
                        } else {
                            "Relative volume"
                        }));
                    });
                    if level != before {
                        if system {
                            preferences.output = Some(level);
                        } else {
                            preferences.audio = level;
                        }
                        self.group_action(Action::Member {
                            key: member.node.key.clone(),
                            expected: member.preferences.clone(),
                            value: preferences,
                        });
                    }
                }
                #[cfg(feature = "android-remote")]
                self.mobile.shared_devices(ui, state, &self.public_key);
            });
    }
}

fn sharing_toggles(
    ui: &mut egui::Ui,
    settings: &mut model::Settings,
    status: Option<&str>,
    visual: &view::WorkspaceVisual,
    layout_supported: bool,
) -> bool {
    use view::{DeviceIcon, device_checkbox};
    ui.horizontal_wrapped(|ui| {
        for (icon, value, label) in [
            (
                DeviceIcon::Keyboard,
                &mut settings.keyboard_enabled,
                "Keyboard",
            ),
            (DeviceIcon::Mouse, &mut settings.mouse_enabled, "Mouse"),
            (DeviceIcon::Headphones, &mut settings.audio_enabled, "Sound"),
            (
                DeviceIcon::Microphone,
                &mut settings.microphone_enabled,
                "Microphone",
            ),
        ] {
            device_checkbox(
                ui,
                icon,
                value,
                label,
                visual.devices[icon.index()].as_ref(),
                true,
            );
        }
    });
    ui.checkbox(&mut settings.clipboard_enabled, tr("Shared clipboard"));
    ui.weak(tr("Text, images, files and folders."));
    if settings.clipboard_enabled {
        ui.weak(tr("Copy or cut on one computer, paste on another."));
        #[cfg(target_os = "macos")]
        ui.weak(tr("Use Send files to receive files on this Mac."));
    }
    if let Some(status) = status {
        ui.weak(tr(status));
    }
    let mut arrange = false;
    ui.horizontal_wrapped(|ui| {
        let edge = ui.checkbox(
            &mut settings.edge,
            tr("Move between computers at the screen edge"),
        );
        let button = ui
            .add_enabled(layout_supported, egui::Button::new(tr("Arrange displays…")))
            .on_disabled_hover_text(tr("Reconnect the workspace to arrange displays."));
        arrange = (edge.changed() && settings.edge && layout_supported) || button.clicked();
    });
    ui.checkbox(
        &mut settings.monitor_enabled,
        tr("Switch the shared monitor"),
    );
    if settings.microphone_enabled {
        egui::CollapsingHeader::new(tr("Microphone level")).show(ui, |ui| {
            ui.add(egui::Slider::new(&mut settings.microphone_level.volume, 0..=100).suffix(" %"));
            ui.checkbox(&mut settings.microphone_level.muted, tr("Mute microphone"));
        });
    }
    arrange
}

pub(super) fn edge_settings(ui: &mut egui::Ui, settings: &mut model::Settings) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("Edge delay"));
        egui::ComboBox::from_id_salt("workspace-edge-delay")
            .width(140.0)
            .selected_text(if settings.edge_delay_ms == 0 {
                tr("No delay")
            } else {
                format!("{} ms", settings.edge_delay_ms)
            })
            .show_ui(ui, |ui| {
                for delay in [0, 150, 300, 500] {
                    ui.selectable_value(
                        &mut settings.edge_delay_ms,
                        delay,
                        if delay == 0 {
                            tr("No delay")
                        } else {
                            format!("{delay} ms")
                        },
                    );
                }
            })
            .response
            .on_hover_text(tr(
                "Keep pushing against the screen edge for the selected delay. Moving away cancels the switch.",
            ));
        ui.checkbox(
            &mut settings.edge_protect_corners,
            tr("Protect screen corners"),
        )
        .on_hover_text(tr("Avoid switching near the corners of a screen."));
    });
}

fn sharing_sources(ui: &mut egui::Ui, settings: &mut model::Settings, state: &Workspace) {
    selection(
        ui,
        "group-input-source",
        "Keyboard & mouse from",
        &mut settings.input,
        state,
    );
    selection(
        ui,
        "group-audio-output",
        "Play all sound on",
        &mut settings.audio,
        state,
    );
    selection(
        ui,
        "group-microphone-source",
        "Microphone from",
        &mut settings.microphone,
        state,
    );
}

fn selection(ui: &mut egui::Ui, id: &str, label: &str, value: &mut Selection, state: &Workspace) {
    ui.vertical(|ui| {
        ui.label(tr(label));
        let caption = match value {
            Selection::Auto => tr("Automatic"),
            Selection::Computer(key) => state
                .members
                .get(key)
                .map(|member| member.node.name.clone())
                .unwrap_or_else(|| tr("Unavailable")),
        };
        egui::ComboBox::from_id_salt(id)
            .width(ui.available_width().min(320.0))
            .selected_text(caption)
            .show_ui(ui, |ui| {
                ui.selectable_value(value, Selection::Auto, tr("Automatic"));
                for member in state.members.values() {
                    ui.add_enabled_ui(member.compatible(), |ui| {
                        ui.selectable_value(
                            value,
                            Selection::Computer(member.node.key.clone()),
                            &member.node.name,
                        );
                    });
                }
            });
    });
}
