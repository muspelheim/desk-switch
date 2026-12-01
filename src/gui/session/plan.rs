//! Reconciles acknowledged device routing plans and shared settings.

use crate::{
    gui::Desktop,
    workspace::{self, Node, Plan},
};

impl Desktop {
    pub(in crate::gui::session) fn refresh_pair_plan(&mut self) -> Node {
        let node = self.local_node();
        if let Some(remote) = &self.pair.remote {
            let keyboard = Plan::can_disable(&node, remote, true);
            let mouse = Plan::can_disable(&node, remote, false);
            let shared = &mut self.prefs.workspace.shared;
            if (!keyboard && !shared.keyboard_enabled) || (!mouse && !shared.mouse_enabled) {
                shared.keyboard_enabled |= !keyboard;
                shared.mouse_enabled |= !mouse;
                self.shared_changed();
            }
        }
        let node = self.local_node();
        let shared = &self.prefs.workspace.shared;
        if shared.microphone_enabled
            && !shared.microphone_level.muted
            && shared.microphone_binding.is_none()
            && let Some(remote) = &self.pair.remote
            && Plan::build(&node, remote).microphone_source.as_ref() == Some(&self.public_key)
        {
            let choices = shared.devices_for(&self.public_key);
            if let Some(device) = workspace::devices::selected(
                &self.pair.devices.microphones,
                choices.microphone.as_deref(),
            ) {
                self.prefs.workspace.shared.microphone_binding =
                    Some(workspace::devices::Binding {
                        computer: self.public_key.clone(),
                        device: device.id.clone(),
                    });
                self.shared_changed();
            }
        }
        let node = self.local_node();
        self.pair.plan = self.pair.remote.as_ref().map(|r| Plan::build(&node, r));
        if let Some(remote) = &self.pair.remote {
            let output = self
                .pair
                .plan
                .as_ref()
                .and_then(|p| p.audio_output.as_deref());
            if output.is_some()
                && self.prefs.workspace.shared.prepare_audio_levels(
                    &self.public_key,
                    &remote.key,
                    output,
                )
            {
                self.shared_changed();
            }
        }
        self.pair.synced = self.pair.scanned
            && self.pair.remote.as_ref().is_some_and(|r| {
                r.hardware.known
                    && !node.ack.is_empty()
                    && node.ack == r.ack
                    && crate::compatibility::Version::current()
                        .require(r.version.as_ref())
                        .is_ok()
            });
        if self
            .prefs
            .workspace
            .apply_pending_monitor(self.monitor_setup_is_local())
        {
            let _ = self.prefs.save(&self.dir);
            self.pair.synced = false;
        }
        node
    }

    pub(in crate::gui) fn shared_changed(&mut self) {
        self.ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
        self.prefs.workspace.shared.changed(&self.public_key);
        self.apply_input_monitor_requirement();
        if let Err(error) = self.prefs.save(&self.dir) {
            self.notice = Some((error.to_string(), true));
        }
    }
}
