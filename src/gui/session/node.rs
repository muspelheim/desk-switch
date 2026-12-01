//! Builds the local computer snapshot shared with the legacy peer.

use crate::{
    discovery,
    gui::Desktop,
    workspace::{self, Node, Plan},
};

impl Desktop {
    pub(in crate::gui) fn local_node(&self) -> Node {
        #[cfg(debug_assertions)]
        if let Some(node) = &self.preview {
            return node.clone();
        }
        let mut node = Node {
            key: self.public_key.clone(),
            name: discovery::computer_name(),
            version: Some(crate::compatibility::Version::current()),
            management: Some(self.local_management()),
            hardware: {
                let mut choices = self.prefs.workspace.shared.devices_for(&self.public_key);
                if let Some(binding) = &self.prefs.workspace.shared.microphone_binding
                    && binding.computer == self.public_key
                {
                    choices.microphone = Some(binding.device.clone());
                }
                workspace::hardware::hardware(&self.pair.devices, &choices, self.pair.scanned)
            },
            devices: workspace::devices::Inventory {
                individual_input: cfg!(target_os = "linux"),
                ..self.pair.devices.clone()
            },
            monitor: self.prefs.workspace.monitor.clone(),
            shared: self.prefs.workspace.shared.clone(),
            input: self
                .input
                .as_ref()
                .filter(|w| w.connected())
                .and_then(|w| w.input_status),
            monitor_input: match self
                .input
                .as_ref()
                .filter(|w| w.running() && !w.stopping && w.monitoring)
            {
                Some(worker) => worker.monitor_input,
                None => match self.monitor.as_ref().filter(|w| w.running() && !w.stopping) {
                    Some(worker) => worker.monitor_input,
                    None => self.pair.monitor_input,
                },
            },
            audio_playing: self
                .audio
                .as_ref()
                .is_some_and(|w| w.running() && w.audio_playing),
            monitor_error: self.monitor.as_ref().and_then(|w| {
                w.switch_error.clone().or_else(|| {
                    (w.exit_ok == Some(false))
                        .then(|| w.logs.back().cloned())
                        .flatten()
                })
            }),
            input_error: self.input.as_ref().and_then(|w| {
                w.switch_error.clone().or_else(|| {
                    (w.exit_ok == Some(false))
                        .then(|| w.logs.back().cloned())
                        .flatten()
                })
            }),
            audio_error: self
                .audio
                .as_ref()
                .filter(|w| w.exit_ok == Some(false))
                .and_then(|w| w.logs.back().cloned()),
            microphone_active: self
                .microphone
                .as_ref()
                .is_some_and(|w| w.running() && !w.stopping && w.audio_playing),
            microphone_error: self
                .microphone
                .as_ref()
                .filter(|w| w.exit_ok == Some(false))
                .and_then(|w| w.logs.back().cloned()),
            ack: String::new(),
            diagnostics: self.diagnostics_snapshot(),
        };
        for error in [
            &mut node.input_error,
            &mut node.audio_error,
            &mut node.microphone_error,
            &mut node.monitor_error,
        ]
        .into_iter()
        .flatten()
        {
            error.truncate(error.floor_char_boundary(2048));
        }
        if let Some(remote) = &self.pair.remote {
            node.ack = Plan::build(&node, remote).digest(&node, remote);
        }
        #[cfg(feature = "android-remote")]
        self.mobile.annotate(&mut node);
        node
    }

    fn diagnostics_snapshot(&self) -> workspace::diagnostics::Diagnostics {
        let mut report = workspace::diagnostics::Diagnostics {
            platform: std::env::consts::OS.into(),
            ..Default::default()
        };
        report.line("Update", self.local_update.status());
        report.line("Pair", &self.pair.status);
        for (name, worker) in [
            ("Input", &self.input),
            ("Monitor", &self.monitor),
            ("Audio", &self.audio),
            ("Microphone", &self.microphone),
        ] {
            if let Some(worker) = worker {
                for line in worker.logs.iter().rev().take(9).rev() {
                    report.line(name, line);
                }
            }
        }
        report
    }
}
