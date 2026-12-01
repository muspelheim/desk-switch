//! Handles desktop switching commands for the legacy paired setup.

use super::{
    Action, Desktop,
    worker::{Kind, Worker},
};
use crate::config;
#[cfg(debug_assertions)]
use crate::lifecycle::InputStatus;
use anyhow::{Context, Result};
use eframe::egui;
use std::time::{Duration, Instant};

/// Debounce consecutive desktop-switch events while the first route settles.
pub(super) const SWITCH_COOLDOWN: Duration = Duration::from_millis(800);

impl Desktop {
    pub(super) fn input_running(&self) -> bool {
        self.input.as_ref().is_some_and(Worker::running)
    }

    pub(super) fn apply_input_monitor_requirement(&mut self) {
        if let Some(worker) = &mut self.input
            && worker.running()
            && !worker.stopping
            && let Err(error) = worker.require_monitor(self.prefs.workspace.shared.monitor_enabled)
        {
            self.notice = Some((error.to_string(), true));
        }
    }

    pub(super) fn audio_running(&self) -> bool {
        self.audio.as_ref().is_some_and(Worker::running)
    }

    pub(super) fn monitor_running(&self) -> bool {
        self.monitor.as_ref().is_some_and(Worker::running)
    }

    pub(super) fn microphone_running(&self) -> bool {
        self.microphone.as_ref().is_some_and(Worker::running)
    }

    pub(super) fn connected(&self) -> bool {
        #[cfg(debug_assertions)]
        if let Some(node) = &self.preview {
            return self.pair.synced && node.input.is_some();
        }
        self.input.as_ref().is_some_and(Worker::connected)
    }

    pub(super) fn start_input(&mut self) -> Result<()> {
        self.save()?;
        config::load_identity(&self.dir).context("сначала создайте ключ этого компьютера")?;
        config::load_peer(&self.dir)
            .context("сначала выполните сопряжение с другим компьютером")?;
        let args = self.prefs.input_args()?;
        self.pair.monitor_input = None;
        let mut worker = Worker::start(Kind::Input, &args, &self.dir, &self.ctx)?;
        worker.require_monitor(self.prefs.workspace.shared.monitor_enabled)?;
        worker.monitoring = self.form.monitor_enabled;
        self.input = Some(worker);
        Ok(())
    }

    pub(super) fn toggle_audio(&mut self) {
        if let Some(state) = self.group.workspace.clone() {
            let mut value = state.settings;
            value.audio_enabled = !value.audio_enabled;
            self.group_action(crate::group::net::Action::Settings {
                expected: state.revision,
                value,
            });
            return;
        }
        self.prefs.workspace.shared.audio_enabled = !self.prefs.workspace.shared.audio_enabled;
        self.shared_changed();
    }

    pub(super) fn switch(&mut self) {
        if self.group.workspace.is_some() {
            self.group_cycle();
            return;
        }
        if self.prefs.workspace.shared.monitor_enabled
            && self.pair.plan.as_ref().is_none_or(|p| p.monitor.is_none())
            && !self
                .pair
                .remote
                .as_ref()
                .is_some_and(|r| crate::workspace::Plan::input_in_use(&self.local_node(), r))
        {
            self.notice = Some((
                "Remember the video connection on both PCs before switching the shared monitor."
                    .into(),
                true,
            ));
            return;
        }
        #[cfg(debug_assertions)]
        if let Some(local) = &mut self.preview {
            local.input = Some(if local.input == Some(InputStatus::Here) {
                InputStatus::Peer
            } else {
                InputStatus::Here
            });
            if let Some(remote) = &mut self.pair.remote {
                remote.input = Some(if local.input == Some(InputStatus::Here) {
                    InputStatus::Peer
                } else {
                    InputStatus::Here
                });
            }
            return;
        }
        if !self.connected()
            || self
                .last_switch
                .is_some_and(|time| time.elapsed() < SWITCH_COOLDOWN)
        {
            return;
        }
        let result = self.input.as_mut().unwrap().command("switch");
        self.last_switch = Some(Instant::now());
        self.message(
            result,
            "Запрос переключения отправлен. Отпустите удерживаемые клавиши и кнопки мыши.",
        );
    }

    pub(super) fn monitor_switch_ready(&self) -> bool {
        if !self.pair.synced {
            return false;
        }
        let local = self.local_node();
        let Some(_inputs) = self
            .pair
            .remote
            .as_ref()
            .and_then(|r| crate::workspace::Plan::monitor_inputs(&local, r))
        else {
            return false;
        };
        if self
            .pair
            .plan
            .as_ref()
            .is_some_and(|p| p.input_source.is_some())
        {
            self.connected() && self.pair.plan.as_ref().is_some_and(|p| p.monitor.is_some())
        } else {
            if !self.pair.remote.as_ref().is_some_and(|remote| {
                crate::workspace::Plan::monitor_only_available(&local, remote)
            }) {
                return false;
            }
            #[cfg(debug_assertions)]
            if self.preview.is_some() {
                return true;
            }
            self.monitor
                .as_ref()
                .is_some_and(|worker| worker.connected())
        }
    }

    pub(super) fn switch_input_for_setup(&mut self) {
        if !self.connected() || !self.pair.synced {
            return;
        }
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            self.notice = Some(("Select the other PC's input in the monitor menu, then remember its connection there. Return input with F11; use the monitor menu to return the picture during this first setup.".into(), false));
            return;
        }
        let result = self
            .input
            .as_mut()
            .context("input service is not ready")
            .and_then(|w| w.command("setup-switch"));
        self.message(result, "Select the other PC's input in the monitor menu, then remember its connection there. Return input with F11; use the monitor menu to return the picture during this first setup.");
    }

    pub(super) fn input_switch_ready(&self) -> bool {
        self.connected()
            && self.pair.synced
            && (!self.prefs.workspace.shared.monitor_enabled
                || self.pair.plan.as_ref().is_some_and(|p| p.monitor.is_some())
                || self
                    .pair
                    .remote
                    .as_ref()
                    .is_some_and(|r| crate::workspace::Plan::input_in_use(&self.local_node(), r)))
    }

    pub(super) fn switch_monitor(&mut self, ctx: &egui::Context) {
        if self.group.workspace.is_some() {
            self.group_cycle();
            return;
        }
        if !self.monitor_switch_ready() {
            self.action(Action::MonitorSetup, ctx);
        } else if self.connected() {
            self.switch();
        } else if self
            .last_switch
            .is_none_or(|time| time.elapsed() >= SWITCH_COOLDOWN)
        {
            self.last_switch = Some(Instant::now());
            let result = self
                .monitor
                .as_mut()
                .context("shared monitor service is not ready")
                .and_then(|worker| worker.command("switch"));
            self.message(result, "Shared monitor switch requested. Use Desk Switch in the other PC's tray to switch back.");
        }
    }
}
