//! Switch controls, shared-monitor setup and device recovery for a linked pair.

use super::{
    components::{card, note, primary},
    theme::palette,
};
#[cfg(target_os = "linux")]
use crate::gui::QueryKind;
use crate::gui::{Action, Desktop};
use eframe::egui;

impl Desktop {
    pub(super) fn pair_controls(&mut self, ui: &mut egui::Ui) {
        card(ui, |ui| {
            self.monitor_choice(ui);
            self.diagram(ui);
            let monitor_only = self
                .pair
                .plan
                .as_ref()
                .is_some_and(|p| p.input_source.is_none())
                && self.prefs.workspace.shared.monitor_enabled;
            ui.horizontal(|ui| {
                ui.add_enabled_ui(
                    if monitor_only {
                        self.monitor_switch_ready()
                    } else {
                        self.input_switch_ready()
                    },
                    |ui| {
                        let label = if monitor_only {
                            "Switch shared monitor"
                        } else if self.prefs.workspace.shared.monitor_enabled {
                            "Switch monitor, keyboard and mouse"
                        } else {
                            "Передать клавиатуру и мышь"
                        };
                        if primary(ui, label).clicked() {
                            if monitor_only {
                                self.switch_monitor(ui.ctx());
                            } else {
                                self.switch();
                            }
                        }
                    },
                );
                note(
                    ui,
                    if monitor_only {
                        "Switch back using Desk Switch on the other PC."
                    } else {
                        "F12 — переключить · F11 — вернуть"
                    },
                );
            });
            if self.prefs.workspace.shared.monitor_enabled {
                ui.horizontal(|ui| {
                    if ui
                        .small_button(crate::i18n::tr("Set up shared monitor…"))
                        .clicked()
                    {
                        self.action(Action::MonitorSetup, ui.ctx());
                    }
                });
            }
            if self.prefs.workspace.shared.monitor_enabled {
                let local = self.local_node();
                for node in [&local].into_iter().chain(self.pair.remote.iter()) {
                    let status =
                        if let Some(input) = node.monitor.input.filter(|_| node.monitor.enabled) {
                            format!(
                                "{} ({input:#04X})",
                                crate::i18n::tr("Connection remembered")
                            )
                        } else {
                            crate::i18n::tr("Remember the connection on this PC")
                        };
                    note(ui, &format!("{}: {status}", node.name));
                    if let Some(error) = &node.monitor_error {
                        ui.colored_label(
                            palette(ui).error,
                            format!(
                                "{}: {}",
                                node.name,
                                crate::i18n::tr(format!("Switch failed: {error}"))
                            ),
                        );
                    }
                }
                let configured =
                    self.pair.remote.as_ref().is_some_and(|r| {
                        crate::workspace::Plan::monitor_inputs(&local, r).is_some()
                    });
                if !configured {
                    if self
                        .pair
                        .plan
                        .as_ref()
                        .is_some_and(|p| p.input_source.is_some())
                        && !self
                            .pair
                            .remote
                            .as_ref()
                            .is_some_and(|r| crate::workspace::Plan::input_in_use(&local, r))
                        && ui
                            .add_enabled(
                                self.connected() && self.pair.synced,
                                egui::Button::new(crate::i18n::tr(
                                    "Switch keyboard and mouse only for setup",
                                )),
                            )
                            .clicked()
                    {
                        self.switch_input_for_setup();
                    }
                    if self.pair.remote.as_ref().is_none_or(|remote| {
                        matches!(
                            crate::workspace::Plan::monitor_setup(&local, remote),
                            crate::workspace::MonitorSetup::ThisPcMissing
                                | crate::workspace::MonitorSetup::OtherPcMissing
                        )
                    }) {
                        note(
                            ui,
                            "One shared monitor is shown in the middle. Remember this PC's video connection on each PC to enable switching.",
                        );
                    }
                    let allowed = self.can_remember_monitor();
                    if self.prefs.workspace.pending_monitor.is_some() {
                        note(
                            ui,
                            "Connection saved. Return the borrowed keyboard and mouse to enable monitor switching safely.",
                        );
                    } else if self.prefs.workspace.monitor.input.is_none() {
                        let disabled = if !allowed {
                            "Сначала верните управление: это единственное устройство ввода на принимающем ПК."
                        } else if self.query.is_some() {
                            "Checking the video connection…"
                        } else {
                            "Монитор пока не найден"
                        };
                        if ui
                            .add_enabled(
                                allowed && self.query.is_none() && !self.monitors.is_empty(),
                                egui::Button::new(crate::i18n::tr(
                                    "Remember this PC's video connection",
                                )),
                            )
                            .on_disabled_hover_text(crate::i18n::tr(disabled))
                            .clicked()
                        {
                            if self
                                .monitors
                                .iter()
                                .any(|m| m.id == self.prefs.workspace.monitor.id)
                            {
                                self.prefs.workspace.monitor.enabled = true;
                                self.remember_monitor();
                            } else {
                                self.action(Action::MonitorSetup, ui.ctx());
                            }
                        }
                    } else if self.pair.remote.as_ref().is_some_and(|remote| {
                        crate::workspace::Plan::monitor_setup(&local, remote)
                            == crate::workspace::MonitorSetup::OtherPcMissing
                    }) {
                        note(
                            ui,
                            "This PC's connection is remembered. Complete the same setup on the other PC.",
                        );
                    }
                }
            }
            if self.pair.plan.as_ref().is_some_and(|p| p.monitor.is_some()) {
                note(
                    ui,
                    "To switch back, open Desk Switch in the destination PC's tray and select the switch action there.",
                );
            }
            if let Some(plan) = &self.pair.plan
                && plan.input_source.is_none()
                && self.pair.synced
            {
                note(
                    ui,
                    if !plan.keyboard_enabled || !plan.mouse_enabled {
                        "Включите передачу нужных устройств или подключите их к принимающему ПК. Источник можно выбрать ниже."
                    } else if self.pair.hardware.input()
                        && self
                            .pair
                            .remote
                            .as_ref()
                            .is_some_and(|r| r.hardware.input())
                    {
                        "Клавиатура и мышь есть на обоих ПК — каждый управляет собой. Источник можно выбрать ниже."
                    } else {
                        "Подключите клавиатуру и мышь к одному из ПК. Проверяем устройства каждые 3 секунды."
                    },
                );
            }
            if self.pair.remote.is_some()
                && (self.pair.input_failed
                    || self.pair.monitor_failed
                    || self.pair.audio_failed
                    || self.pair.microphone_failed
                    || self.pair.remote.as_ref().is_some_and(|r| {
                        r.input_error.is_some()
                            || r.monitor_error.is_some()
                            || r.audio_error.is_some()
                            || r.microphone_error.is_some()
                    }))
            {
                ui.separator();
                note(
                    ui,
                    "The pair is connected. A device needs attention; see the message below or Diagnostics.",
                );
                for node in std::iter::once(self.local_node()).chain(self.pair.remote.clone()) {
                    if node.input_error.as_deref().is_some_and(|e| {
                        e.contains("Permission denied") || e.contains("os error 13")
                    }) {
                        ui.colored_label(
                            palette(ui).error,
                            format!(
                                "{}: {}",
                                node.name,
                                crate::i18n::tr(
                                    "Keyboard and mouse access is required on this PC."
                                )
                            ),
                        );
                    }
                }
                #[cfg(target_os = "linux")]
                if self.prefs.role == "host"
                    && !self.form.capture_devices.is_empty()
                    && self.local_node().input_error.as_deref().is_some_and(|e| {
                        e.contains("Permission denied") || e.contains("os error 13")
                    })
                {
                    note(
                        ui,
                        "Ubuntu remembers permission for the selected keyboard and mouse after one system approval, including USB reconnection and restart. Wayland permission is separate.",
                    );
                    if ui
                        .add_enabled(
                            self.query.is_none(),
                            egui::Button::new(crate::i18n::tr("Allow keyboard and mouse access")),
                        )
                        .clicked()
                    {
                        self.scan(QueryKind::InputAccess);
                    }
                }
                if ui
                    .button(crate::i18n::tr("Повторить подключение устройств"))
                    .clicked()
                {
                    self.retry_devices();
                }
            }
        });
    }
}
