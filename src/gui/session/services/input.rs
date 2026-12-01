//! Configures the legacy input worker for the selected devices.

use super::worker_endpoint;
use crate::{
    config,
    gui::{Desktop, worker::Kind},
    workspace::{self, Plan},
};
use std::net::SocketAddr;

impl Desktop {
    pub(super) fn reconcile_input(&mut self, plan: &Plan, address: SocketAddr) {
        let mut input_profile = String::new();
        if let Some(source) = plan.input_source.as_ref() {
            let host = source == &self.public_key;
            self.prefs.role = if host { "host" } else { "receiver" }.into();
            self.prefs.address = worker_endpoint(address, workspace::INPUT_PORT, !host).to_string();
            self.form.monitor_enabled = plan.monitor.is_some();
            self.form.sharing = config::InputSharing {
                keyboard: plan.keyboard_enabled,
                mouse: plan.mouse_enabled,
            };
            self.form.monitor_id = self.prefs.workspace.monitor.id.clone();
            if let Some(inputs) = plan.monitor {
                self.form.host_code = format!("{:02X}", inputs.host);
                self.form.peer_code = format!("{:02X}", inputs.peer);
            }
            self.form.edge_mode = if plan.edge {
                if plan.monitor.is_some() {
                    "video"
                } else {
                    "input"
                }
            } else {
                "off"
            }
            .into();
            self.form.edge_screen = "auto".into();
            self.form.edge_side = if (self.public_key == plan.purple) == plan.purple_on_left {
                "right"
            } else {
                "left"
            }
            .into();
            let choices = self.prefs.workspace.shared.devices_for(&self.public_key);
            self.form.capture_devices = self
                .pair
                .selected_input_endpoints(&choices)
                .map(|d| d.path.to_string_lossy())
                .collect::<Vec<_>>()
                .join("\n");
            self.form.capture_keyboard = choices.keyboard.and_then(|id| {
                self.pair
                    .inputs
                    .iter()
                    .find(|d| d.info.id == id)
                    .map(|d| d.path.clone())
            });
            self.form.capture_mouse = choices.mouse.and_then(|id| {
                self.pair
                    .inputs
                    .iter()
                    .find(|d| d.info.id == id)
                    .map(|d| d.path.clone())
            });
            input_profile = format!(
                "{}:{}:{}",
                self.prefs.role,
                self.prefs.address,
                toml::to_string(&self.form.document().unwrap_or_default()).unwrap_or_default()
            );
            #[cfg(target_os = "linux")]
            if host {
                // Use the generation captured with the hardware inventory. A
                // reused event path must not bind a stale selected identity to
                // a different device before the next hardware scan.
                for device in self.pair.inputs.iter().filter(|device| {
                    self.form
                        .capture_devices
                        .lines()
                        .any(|path| std::path::Path::new(path) == device.path)
                }) {
                    input_profile
                        .push_str(&format!("\n{}:{:?}", device.info.id, device.generation));
                }
            }
        }
        if input_profile != self.pair.input_profile {
            if let Some(worker) = &mut self.input {
                worker.stop();
            }
            self.pair.input_profile = input_profile.clone();
            self.pair.input_failed = false;
        }
        if !input_profile.is_empty()
            && self.monitor_running()
            && let Some(worker) = &mut self.monitor
        {
            worker.stop();
        }
        if !input_profile.is_empty()
            && !self.input_running()
            && !self.monitor_running()
            && !self.pair.input_failed
        {
            let result = self.start_input();
            if let Err(error) = result {
                self.pair.input_failed = true;
                let error = format!("{error:#}");
                self.device_notice = Some((Kind::Input, error.clone()));
                self.notice = Some((error, true));
            }
        }
    }
}
