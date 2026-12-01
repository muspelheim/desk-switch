//! Dispatches workspace commands and chooses the next input destination.

use crate::{group::net::Action, gui::Desktop, workspace};
use anyhow::{Context, Result};
use eframe::egui;

impl Desktop {
    pub(in crate::gui) fn management_send_to(
        &self,
        target: &str,
        message: workspace::management::Message,
    ) -> Result<()> {
        if self.legacy_management_target(target) {
            return self.send_legacy_management(target, message);
        }
        if let Some(service) = &self.group.service {
            service.action(Action::Manage {
                target: target.into(),
                message,
            })
        } else {
            self.pair
                .service
                .as_ref()
                .context("The computer is disconnected")?
                .manage(message)
        }
    }
    pub(in crate::gui) fn management_reply(&self, message: workspace::management::Message) {
        if let Some(target) = self
            .group
            .reply_target
            .as_ref()
            .or(self.group.cable_target.as_ref())
        {
            let _ = self.management_send_to(target, message);
        } else if let Some(service) = &self.pair.service {
            let _ = service.manage(message);
        }
    }
    pub(in crate::gui) fn group_action(&mut self, action: Action) {
        if self.group.preview {
            if let Some(state) = &mut self.group.workspace {
                match action {
                    Action::Settings { expected, value } => {
                        let _ = state.set_settings(expected, value);
                        state.bind_microphone();
                    }
                    Action::Member {
                        key,
                        expected,
                        value,
                    } => {
                        let _ = state.set_member(&key, &expected, value);
                    }
                    Action::Activate { key } => {
                        if state.activate(&self.public_key, &key, None).is_ok()
                            && let Some(command) = state.monitor_command.clone()
                        {
                            let _ = state.monitor_result(&command.writer, command.id, None);
                        }
                    }
                    Action::ActivateEdge { key, position } => {
                        if state
                            .activate(&self.public_key, &key, Some(position))
                            .is_ok()
                            && let Some(command) = state.monitor_command.clone()
                        {
                            let _ = state.monitor_result(&command.writer, command.id, None);
                        }
                    }
                    Action::SetLayout { expected, layout } => {
                        let _ = state.set_layout(expected, layout);
                    }
                    Action::ActivateDisplay { target, entry } => {
                        if state
                            .activate_display(&self.public_key, target, entry)
                            .is_ok()
                            && let Some(command) = state.monitor_command.clone()
                            && command.result.is_none()
                        {
                            let _ = state.monitor_result(&command.writer, command.id, None);
                        }
                    }
                    Action::CrossEdge { crossing } => {
                        if let Ok(Some(activation)) = crate::group::layout::resolve_crossing(
                            state,
                            &self.public_key,
                            crossing,
                        ) {
                            let _ = state.activate_display(
                                &self.public_key,
                                activation.target,
                                Some(activation.entry),
                            );
                        }
                    }
                    Action::ReturnInput => {
                        let _ = state.return_input();
                    }
                    Action::EdgePause(paused) => state.edge_paused = paused,
                    _ => {}
                }
                #[cfg(debug_assertions)]
                crate::gui::preview::sync_input_status(state);
            }
            self.ctx.request_repaint_of(egui::ViewportId::ROOT);
            return;
        }
        if let Action::Manage { target, message } = &action {
            if let Err(error) = self.management_send_to(target, message.clone()) {
                self.notice = Some((error.to_string(), true));
            }
            return;
        }
        if let Some(service) = &self.group.service
            && let Err(error) = service.action(action)
        {
            self.notice = Some((error.to_string(), true));
        }
    }
    pub(in crate::gui) fn group_cycle(&mut self) {
        let Some(state) = &self.group.workspace else {
            return;
        };
        let keys = state
            .members
            .values()
            .filter(|member| member.compatible())
            .map(|member| member.node.key.clone())
            .collect::<Vec<_>>();
        if keys.len() < 2 {
            return;
        }
        let current = state
            .active_input
            .as_ref()
            .and_then(|active| keys.iter().position(|key| key == active))
            .unwrap_or(0);
        let key = keys[(current + 1) % keys.len()].clone();
        let position = self.group.data.cycle_position.take();
        self.group_action(if let Some(position) = position {
            Action::ActivateEdge { key, position }
        } else {
            Action::Activate { key }
        });
    }
}
