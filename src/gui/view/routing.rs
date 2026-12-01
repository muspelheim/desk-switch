//! Legacy input and monitor routing controls.

use super::{
    components::{card, note, subheading},
    theme::{contrast_color, palette, peer_color},
};
use crate::gui::Desktop;
use eframe::egui;

impl Desktop {
    pub(super) fn routing(&mut self, ui: &mut egui::Ui) {
        use crate::workspace::Selection;
        let remote = self.pair.remote.as_ref().unwrap().clone();
        let local = self.local_node();
        let before = self.prefs.workspace.shared.clone();
        card(ui, |ui| {
            subheading(ui, "Общие устройства");
            note(
                ui,
                "Меняйте на любом ПК — второй получит настройки автоматически.",
            );
            let shared = &mut self.prefs.workspace.shared;
            ui.horizontal(|ui| {
                for (keyboard, enabled, label) in [
                    (true, &mut shared.keyboard_enabled, "Клавиатура"),
                    (false, &mut shared.mouse_enabled, "Мышь"),
                ] {
                    ui.add_enabled(crate::workspace::Plan::can_disable(&local, &remote, keyboard),
                        egui::Checkbox::new(enabled, crate::i18n::tr(label)))
                        .on_disabled_hover_text(crate::i18n::tr("Сначала верните управление: это единственное устройство ввода на принимающем ПК."));
                }

            });
            if !crate::workspace::Plan::can_disable(&local, &remote, true)
                || !crate::workspace::Plan::can_disable(&local, &remote, false)
            {
                note(
                    ui,
                    "Сначала верните управление: это единственное устройство ввода на принимающем ПК.",
                );
            }
            for (label, id, value) in [
                ("Клавиатура и мышь", "input-owner", &mut shared.input),
                ("Общая акустика", "audio-owner", &mut shared.audio),
            ] {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr(label));
                    let caption = match value {
                        Selection::Auto => crate::i18n::tr("Автоматически"),
                        Selection::Computer(key) => {
                            if key == &local.key {
                                local.name.clone()
                            } else {
                                remote.name.clone()
                            }
                        }
                    };
                    ui.add_enabled_ui(
                        id != "input-owner"
                            || (crate::workspace::Plan::can_disable(&local, &remote, true)
                                && crate::workspace::Plan::can_disable(&local, &remote, false)
                                && !crate::workspace::Plan::input_in_use(&local, &remote)),
                        |ui| {
                            egui::ComboBox::from_id_salt(id)
                                .width(260.0)
                                .selected_text(caption)
                                .show_ui(ui, |ui| {
                                    ui.selectable_value(
                                        value,
                                        Selection::Auto,
                                        crate::i18n::tr("Автоматически"),
                                    );
                                    ui.selectable_value(
                                        value,
                                        Selection::Computer(local.key.clone()),
                                        &local.name,
                                    );
                                    ui.selectable_value(
                                        value,
                                        Selection::Computer(remote.key.clone()),
                                        &remote.name,
                                    );
                                });
                        },
                    );
                });
            }
            ui.checkbox(
                &mut shared.audio_enabled,
                crate::i18n::tr("Использовать общую акустику"),
            );
            let output = self
                .pair
                .plan
                .as_ref()
                .and_then(|p| p.audio_output.as_deref())
                .and_then(|key| [&local, &remote].into_iter().find(|n| n.key == key));
            if let Some(output) = output {
                note(ui, &format!("Выход: {}", output.hardware.audio_name));
            }
            ui.add_enabled_ui(shared.audio_enabled && output.is_some(), |ui| {
                for (node, label) in [(&local, "Этот компьютер"), (&remote, "Другой компьютер")]
                {
                    let color = if !self.pair.synced {
                        palette(ui).muted
                    } else {
                        let purple = self
                            .pair
                            .plan
                            .as_ref()
                            .is_some_and(|plan| plan.purple == node.key);
                        contrast_color(peer_color(usize::from(purple)), ui.visuals().dark_mode)
                    };
                    ui.colored_label(color, format!("{} · {}", crate::i18n::tr(label), node.name));
                    note(
                        ui,
                        if output.is_some_and(|output| output.key == node.key) {
                            "System volume of the shared output"
                        } else {
                            "Relative to the shared output's system volume"
                        },
                    );
                    let mut level = shared.audio_level(&node.key);
                    let changed = ui
                        .horizontal(|ui| {
                            let volume = ui
                                .add(egui::Slider::new(&mut level.volume, 0..=100).suffix(" %"))
                                .changed();
                            ui.checkbox(&mut level.muted, crate::i18n::tr("Без звука"))
                                .changed()
                                || volume
                        })
                        .inner;
                    if changed {
                        shared.audio_levels.insert(node.key.clone(), level);
                    }
                }
            });
            note(
                ui,
                "The listening PC controls system volume. The other PC is relative to it: 90% × 50% = 45%.",
            );
            ui.separator();
            let mic_before = (shared.microphone_enabled, shared.microphone.clone());
            ui.checkbox(
                &mut shared.microphone_enabled,
                crate::i18n::tr("Shared microphone"),
            );
            if shared.microphone_enabled {
                ui.horizontal(|ui| {
                    ui.label(crate::i18n::tr("Microphone source"));
                    let caption = match &shared.microphone {
                        Selection::Auto => crate::i18n::tr("Автоматически"),
                        Selection::Computer(key) => {
                            if key == &local.key {
                                local.name.clone()
                            } else {
                                remote.name.clone()
                            }
                        }
                    };
                    egui::ComboBox::from_id_salt("microphone-owner")
                        .selected_text(caption)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut shared.microphone,
                                Selection::Auto,
                                crate::i18n::tr("Автоматически"),
                            );
                            for node in [&local, &remote] {
                                ui.selectable_value(
                                    &mut shared.microphone,
                                    Selection::Computer(node.key.clone()),
                                    &node.name,
                                );
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Slider::new(&mut shared.microphone_level.volume, 0..=100)
                            .suffix(" %"),
                    );
                    ui.checkbox(
                        &mut shared.microphone_level.muted,
                        crate::i18n::tr("Mute microphone"),
                    );
                });
                note(
                    ui,
                    "Select Desk Switch microphone in your calling app. On Windows select the virtual cable's recording endpoint (CABLE Output).",
                );
                if self
                    .pair
                    .plan
                    .as_ref()
                    .is_some_and(|p| p.microphone_source.is_none())
                    && !shared.microphone_level.muted
                {
                    note(
                        ui,
                        "Microphone paused: check the selected microphone and the receiving PC's virtual input in Settings.",
                    );
                } else if local.microphone_active && remote.microphone_active {
                    note(ui, "Shared microphone active");
                }
                note(
                    ui,
                    "Mute stops microphone capture. Local apps can still use their physical microphone.",
                );
            }
            if mic_before != (shared.microphone_enabled, shared.microphone.clone()) {
                shared.microphone_binding = None;
            }
            ui.horizontal(|ui| {
                ui.add_enabled(
                    shared.mouse_enabled,
                    egui::Checkbox::new(
                        &mut shared.edge,
                        crate::i18n::tr("Переход мышью через край экрана"),
                    ),
                );
                if shared.edge {
                    let purple = local.key < remote.key;
                    let mut local_left = purple == shared.purple_on_left;
                    egui::ComboBox::from_id_salt("local-edge")
                        .selected_text(crate::i18n::tr(if local_left {
                            "Правый край"
                        } else {
                            "Левый край"
                        }))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(
                                &mut local_left,
                                false,
                                crate::i18n::tr("Левый край"),
                            );
                            ui.selectable_value(
                                &mut local_left,
                                true,
                                crate::i18n::tr("Правый край"),
                            );
                        });
                    shared.purple_on_left = purple == local_left;
                }
            });
            if ui.small_button(crate::i18n::tr("Разорвать пару")).clicked() {
                self.forget_pair();
            }
        });
        if self.prefs.workspace.shared != before {
            self.shared_changed();
        }
    }

    pub(super) fn monitor_choice(&mut self, ui: &mut egui::Ui) {
        let local = self.local_node();
        let active = self.pair.remote.as_ref().is_some_and(|remote| {
            crate::workspace::Plan::input_in_use(&local, remote)
                && self
                    .pair
                    .plan
                    .as_ref()
                    .is_some_and(|plan| plan.monitor.is_some())
        });
        if ui
            .add_enabled(
                !active,
                egui::Checkbox::new(
                    &mut self.prefs.workspace.shared.monitor_enabled,
                    crate::i18n::tr("Общий монитор"),
                ),
            )
            .on_disabled_hover_text(crate::i18n::tr(
                "Сначала верните управление: это единственное устройство ввода на принимающем ПК.",
            ))
            .changed()
        {
            self.shared_changed();
        }
    }

    pub(super) fn local_monitor(&mut self, ui: &mut egui::Ui) {
        let mut changed = false;
        let open = self.monitor_setup_open;
        let show_choice = self.pair.remote.is_none();
        let local = self.local_node();
        let can_configure = self.can_remember_monitor();
        card(ui, |ui| {
            let header = egui::CollapsingHeader::new(crate::i18n::tr(if show_choice {
                "Set up shared monitor…"
            } else {
                "Monitor connection on this PC"
            }))
                .id_salt("local-monitor")
                .open(open.then_some(true))
                .show(ui, |ui| {
                    if show_choice {
                        self.monitor_choice(ui);
                    }
                    if !self.prefs.workspace.shared.monitor_enabled {
                        if !show_choice {
                            note(ui, "Select Shared monitor above to configure video input switching.");
                        }
                        return;
                    }
                    note(ui, "Each PC remembers its own video connection. Set this up once on each PC while its picture is visible.");
                    ui.add_enabled_ui(can_configure, |ui| {
                        let old_id = self.prefs.workspace.monitor.id.clone();
                        let selected = self.monitors.iter().find(|m| m.id == old_id)
                            .map(|m| m.name.as_str()).unwrap_or("Монитор пока не найден");
                        egui::ComboBox::from_id_salt("own-monitor")
                            .width(ui.available_width()).selected_text(crate::i18n::tr(selected))
                            .show_ui(ui, |ui| {
                                for monitor in &self.monitors {
                                    if ui.selectable_value(&mut self.prefs.workspace.monitor.id,
                                        monitor.id.clone(), &monitor.name).changed() {
                                        self.prefs.workspace.monitor.name = monitor.name.clone();
                                        self.prefs.workspace.monitor.fingerprint = monitor.fingerprint.clone();
                                    }
                                }
                            });
                        if old_id != self.prefs.workspace.monitor.id {
                            self.prefs.workspace.monitor.input = None;
                            self.prefs.workspace.pending_monitor = None;
                            changed = true;
                        }
                        if self.query.is_some() { ui.spinner(); }
                        else if self.prefs.workspace.pending_monitor.is_some() {
                            note(ui, "Connection saved. Return the borrowed keyboard and mouse to enable monitor switching safely.");
                        } else if self.prefs.workspace.monitor.input.is_some() {
                            note(ui, "Текущее подключение этого ПК запомнено.");
                        } else {
                            note(ui, "Video connection not set up");
                        }
                        if ui.small_button(crate::i18n::tr("Запомнить текущее подключение заново")).clicked() {
                            self.prefs.workspace.monitor.enabled = true;
                            changed = true;
                        }
                        if self.pair.remote.as_ref().is_some_and(|remote| crate::workspace::Plan::monitor_inputs(&local, remote).is_none()) {
                            note(ui, "Для переключения выберите этот же общий монитор на втором ПК. Оба текущих входа должны быть разными.");
                        }

                    });
                    if !can_configure {
                        note(ui, "Сначала верните управление: это единственное устройство ввода на принимающем ПК.");
                    }
                    note(ui, "Чтение подключения не переключает монитор. Без настройки обоих ПК передаются только клавиатура и мышь.");
                });
            if open {
                header
                    .header_response
                    .scroll_to_me(Some(egui::Align::Center));
            }
        });
        self.monitor_setup_open = false;
        if changed {
            self.remember_monitor();
        }
    }
}
