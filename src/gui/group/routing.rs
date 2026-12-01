//! Coordinates shared input, audio, clipboard and display routes.

#[cfg(target_os = "linux")]
use crate::gui::QueryKind;
use crate::{
    group::{model::Workspace, net::Action},
    gui::Desktop,
};
use eframe::egui;
use std::collections::BTreeMap;

impl Desktop {
    pub(super) fn tick_group_routes(&mut self, ctx: &egui::Context) {
        let state = self.group.workspace.clone();
        #[cfg(feature = "android-remote")]
        if self.mobile.route(
            state.as_ref(),
            &self.public_key,
            self.quitting || self.local_update.install_queued() || self.prefs.pause_local_sharing,
            self.group.service.as_ref(),
        ) {
            self.discovery = None;
            ctx.request_repaint();
        }
        let Some(state) = state else {
            return;
        };
        self.sync_group_selection(&state);
        self.tick_share_services(&state, ctx);
        self.tick_group_monitor(&state, ctx);
    }

    fn sync_group_selection(&mut self, state: &Workspace) {
        if self.group.selected.is_empty() {
            self.group.selected = self.public_key.clone();
        }
        let focused = self
            .group
            .update_target
            .as_ref()
            .unwrap_or(&self.group.selected);
        self.pair.remote = state
            .members
            .get(focused)
            .filter(|member| member.node.key != self.public_key)
            .map(|member| member.node.clone());
        self.pair.synced = state
            .members
            .values()
            .filter(|member| member.online)
            .count()
            > 1;
        self.peer_key = focused.clone();
        self.settings_remote = focused != &self.public_key;
        self.prefs.workspace.peer_name = self
            .pair
            .remote
            .as_ref()
            .map(|node| node.name.clone())
            .unwrap_or_default();
    }

    fn tick_share_services(&mut self, state: &Workspace, ctx: &egui::Context) {
        if let Some(clipboard) = &self.group.clipboard {
            let enabled = state.settings.clipboard_enabled && !self.prefs.pause_local_sharing;
            clipboard.enabled(enabled);
            for (mime, bytes, digest) in clipboard.poll().into_iter().filter(|_| enabled) {
                self.group_action(Action::Clipboard {
                    mime,
                    bytes,
                    digest,
                });
            }
        }
        self.update_file_transfers(state);
        let mut specs = if self.quitting || self.local_update.install_queued() {
            BTreeMap::new()
        } else {
            match self.group.data.desired(
                state,
                &self.public_key,
                &self.pair.inputs,
                self.prefs.show_remote_cursor,
            ) {
                Ok(specs) => specs,
                Err(error) => {
                    self.notice = Some((error.to_string(), true));
                    BTreeMap::new()
                }
            }
        };
        if self.prefs.pause_local_sharing {
            specs.retain(|_, spec| spec.kind != crate::gui::worker::Kind::MicrophoneSend);
        }
        self.group.data.tick(specs, &self.dir, ctx);
        #[cfg(target_os = "linux")]
        self.request_group_input_access_if_needed(ctx);
        if self.group.data.cycle {
            self.group.data.cycle = false;
            self.group_cycle();
        }
        if let Some(crossing) = self.group.data.crossing.take() {
            self.group_action(Action::CrossEdge { crossing });
        }
        self.tick_group_input_return(state, ctx);
        if std::mem::take(&mut self.group.data.input_recovered) {
            clear_recovered_input_notice(&mut self.notice, &mut self.group.input_notice);
        }
        if let Some(error) = self.group.data.error.take() {
            if self.group.data.input_notice.take().as_deref() == Some(error.as_str()) {
                self.group.input_notice = Some(error.clone());
            }
            self.notice = Some((error, true));
        }
    }

    fn tick_group_input_return(&mut self, state: &Workspace, ctx: &egui::Context) {
        if self.group.data.returned {
            self.group.data.returned = false;
            if !self.group.return_pending {
                self.group.return_request = Some(state.input_request);
                self.group.return_retry_at = None;
            }
            self.group.return_pending = true;
        }
        if self.group.return_pending {
            let source = state.plan().input;
            let acknowledged = state.active_input == source && state.input_intent == source;
            let superseded = self
                .group
                .return_request
                .is_some_and(|request| state.input_request > request);
            if acknowledged || superseded {
                self.group.return_pending = false;
                self.group.return_request = None;
                self.group.return_retry_at = None;
            } else if !state.switch_pending()
                && state
                    .members
                    .get(&state.hub)
                    .is_some_and(|member| member.online)
            {
                let now = std::time::Instant::now();
                if self.group.return_retry_at.is_none_or(|until| now >= until) {
                    self.group.return_retry_at = Some(now + std::time::Duration::from_secs(1));
                    self.group_action(Action::ReturnInput);
                }
                if let Some(until) = self.group.return_retry_at {
                    ctx.request_repaint_after_for(
                        until.saturating_duration_since(now),
                        egui::ViewportId::ROOT,
                    );
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    fn request_group_input_access_if_needed(&mut self, ctx: &egui::Context) {
        if self.quitting
            || self.local_update.install_queued()
            || self.query.is_some()
            || self
                .group
                .workspace
                .as_ref()
                .and_then(|state| state.plan().input)
                .as_deref()
                != Some(self.public_key.as_str())
        {
            return;
        }
        if let Some(delay) = self.group.data.permission_retry_after() {
            ctx.request_repaint_after(delay);
            return;
        }
        if !self.group.data.permission_denied() {
            return;
        }
        let paths = self.input_permission_paths();
        if paths.is_empty() {
            return;
        }
        let selection = self.input_access_selection();
        // udev can restore a saved grant just after the first device open. Give
        // the selected native profile one retry before requesting new access.
        if paths.iter().all(|path| std::fs::File::open(path).is_ok())
            && self
                .group
                .input_permission_retries
                .insert(selection.clone())
        {
            self.group.data.retry();
            return;
        }
        if !self.pair.input_access_attempts.contains(&selection) {
            // scan records this selection before launching the helper. A denied
            // or cancelled request therefore cannot reopen itself on the next tick.
            self.scan(QueryKind::InputAccess);
        }
    }
}

fn clear_recovered_input_notice(
    notice: &mut Option<(String, bool)>,
    input_notice: &mut Option<String>,
) {
    if let Some(previous) = input_notice.take()
        && notice
            .as_ref()
            .is_some_and(|(message, error)| *error && *message == previous)
    {
        *notice = None;
    }
}

#[cfg(test)]
mod tests {
    use super::clear_recovered_input_notice;

    #[test]
    fn input_recovery_clears_only_its_owned_notice_and_never_an_update_or_monitor_error() {
        let old = "peer heartbeat timed out (last reply 1761 ms ago)".to_owned();
        let mut notice = Some((old.clone(), true));
        clear_recovered_input_notice(&mut notice, &mut Some(old.clone()));
        assert!(notice.is_none());
        for message in ["Monitor switch failed", "Could not download the update"] {
            let mut notice = Some((message.to_owned(), true));
            clear_recovered_input_notice(&mut notice, &mut Some(old.clone()));
            assert_eq!(notice, Some((message.to_owned(), true)));
        }
    }
}
