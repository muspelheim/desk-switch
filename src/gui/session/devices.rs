//! Applies legacy pair device probes and controls monitor and input setup.

use crate::{
    gui::{Desktop, QueryKind},
    workspace::{Plan, hardware::Probe},
};
#[cfg(target_os = "linux")]
use std::time::Duration;

impl Desktop {
    #[cfg(target_os = "linux")]
    pub(in crate::gui) fn input_permission_paths(&self) -> Vec<String> {
        if self.group.service.is_some() {
            return self
                .group
                .data
                .input_permission_paths()
                .into_iter()
                .take(16)
                .map(|path| path.to_string_lossy().into_owned())
                .collect();
        }
        let choices = self.prefs.workspace.shared.devices_for(&self.public_key);
        self.pair
            .selected_input_endpoints(&choices)
            .take(16)
            .map(|d| d.path.to_string_lossy().into_owned())
            .collect()
    }

    pub(in crate::gui::session) fn poll_pair_hardware(&mut self) {
        if let Some(snapshot) = self.pair.probe.as_ref().and_then(Probe::poll) {
            if let Some(error) = snapshot.error {
                self.pair.status = error;
            }
            self.pair.scanned = snapshot.hardware.known;
            self.pair.hardware = snapshot.hardware;
            self.pair.inputs = snapshot.inputs;
            self.pair.devices = snapshot.devices;
            self.monitors = snapshot.displays;
            let monitor = &mut self.prefs.workspace.monitor;
            if monitor.id.is_empty() && self.monitors.len() == 1 {
                let found = &self.monitors[0];
                monitor.id = found.id.clone();
                monitor.name = found.name.clone();
                monitor.fingerprint = found.fingerprint.clone();
                if monitor.enabled {
                    self.remember_monitor();
                }
            }
        }
        if self.pair.monitor_setup_pending {
            for worker in [&mut self.input, &mut self.monitor].into_iter().flatten() {
                worker.stop();
            }
            if self.query.is_none() && !self.input_running() && !self.monitor_running() {
                self.pair.monitor_setup_pending = false;
                self.scan(QueryKind::Monitors);
            }
        }
    }

    pub(in crate::gui) fn remember_monitor(&mut self) {
        if !self.prefs.workspace.shared.monitor_enabled {
            return;
        }
        if !self.prefs.workspace.monitor.enabled {
            self.prefs.workspace.pending_monitor = None;
        }
        if self.prefs.workspace.monitor.enabled && !self.prefs.workspace.monitor.id.is_empty() {
            if !self.monitor_setup_is_local() && self.can_remember_monitor() {
                self.scan(QueryKind::Monitors);
                return;
            }
            self.prefs.workspace.monitor.input = None;
            self.pair.monitor_input = None;
            self.pair.monitor_setup_pending = true;
        }
        if let Err(e) = self.prefs.save(&self.dir) {
            self.notice = Some((e.to_string(), true));
        }
    }

    pub(in crate::gui) fn monitor_setup_is_local(&self) -> bool {
        let local = self.local_node();
        self.pair.remote.as_ref().is_none_or(|remote| {
            !Plan::input_in_use(&local, remote)
                && Plan::can_disable(&local, remote, true)
                && Plan::can_disable(&local, remote, false)
        })
    }

    pub(in crate::gui) fn can_remember_monitor(&self) -> bool {
        self.monitor_setup_is_local()
            || self.prefs.workspace.monitor.input.is_none()
                && !self.monitor_running()
                && self.input.as_ref().is_none_or(|w| !w.monitoring)
    }

    pub(in crate::gui) fn retry_devices(&mut self) {
        self.group.data.retry();
        if let Some((_, error)) = self.device_notice.take()
            && self
                .notice
                .as_ref()
                .is_some_and(|(message, failed)| *failed && message == &error)
        {
            self.notice = None;
        }
        self.pair.input_failed = false;
        self.pair.monitor_failed = false;
        self.pair.audio_failed = false;
        self.pair.microphone_failed = false;
        self.pair.microphone_capture = None;
    }

    #[cfg(target_os = "linux")]
    pub(in crate::gui) fn request_input_access_if_needed(&mut self) {
        if self.quitting
            || self.local_update.install_queued()
            || self.group.service.is_some()
            || !self.pair.synced
            || !self.pair.input_failed
            || self.prefs.role != "host"
            || self.query.is_some()
            || self.input_permission_paths().is_empty()
        {
            return;
        }
        let permission_denied = self.input.as_ref().is_some_and(|worker| {
            worker.age() >= Duration::from_secs(2)
                && worker
                    .logs
                    .iter()
                    .any(|line| crate::gui::input_permission_error(line))
        });
        if permission_denied {
            // udev may finish restoring an existing grant just after the first
            // open failed. Retry that open before considering a new auth dialog.
            if self
                .input_permission_paths()
                .iter()
                .all(|path| std::fs::File::open(path).is_ok())
            {
                self.pair.input_failed = false;
            } else if !self
                .pair
                .input_access_attempts
                .contains(&self.input_access_selection())
            {
                self.scan(QueryKind::InputAccess);
            }
        }
    }
}
