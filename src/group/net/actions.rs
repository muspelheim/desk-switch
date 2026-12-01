//! Applies replicated workspace actions and tracks direct update receipts.

use super::Action;
use crate::{group::model::Workspace, workspace};
use anyhow::{Result, bail, ensure};
use std::collections::VecDeque;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct UpdateReceipts(VecDeque<(String, workspace::update::Message)>);
impl UpdateReceipts {
    fn queued(&self, target: &str, message: &workspace::update::Message) -> bool {
        self.0
            .iter()
            .any(|(peer, value)| peer == target && value == message)
    }
    pub(super) fn permit(&self, target: &str, message: &workspace::update::Message) -> Result<()> {
        ensure!(
            self.0.len() < 128 || self.queued(target, message),
            "Too many update commands are awaiting delivery"
        );
        Ok(())
    }
    pub(super) fn remember(&mut self, target: String, message: workspace::update::Message) {
        if !self.queued(&target, &message) {
            self.0.push_back((target, message));
        }
    }
    pub(super) fn confirm(&mut self, source: &str, message: &workspace::update::Message) -> bool {
        let Some(index) = self
            .0
            .iter()
            .position(|(peer, value)| peer == source && value == message)
        else {
            return false;
        };
        self.0.remove(index);
        true
    }
    pub(super) fn closed(&mut self, peer: &str, _hub: &str) {
        self.0.retain(|(target, _)| target != peer);
    }
}

pub(super) fn apply_global(action: Action, source: &str, state: &mut Workspace) -> Result<()> {
    ensure!(
        state.members.contains_key(source),
        "Unknown workspace member"
    );
    match action {
        Action::SetLayout { expected, layout } => state.set_layout(expected, layout)?,
        Action::ActivateDisplay { target, entry } => {
            state.activate_display(source, target, entry)?
        }
        Action::CrossEdge { crossing } => {
            if let Some(activation) =
                crate::group::layout::resolve_crossing(state, source, crossing)?
            {
                state.activate_display(source, activation.target, Some(activation.entry))?;
            }
        }
        Action::Settings { expected, value } => {
            state.set_settings(expected, value)?;
            state.bind_microphone();
        }
        Action::Member {
            key,
            expected,
            value,
        } => state.set_member(&key, &expected, value)?,
        Action::Activate { key } => state.activate(source, &key, None)?,
        Action::ActivateEdge { key, position } => state.activate(source, &key, Some(position))?,
        Action::ReturnInput => state.return_input()?,
        Action::EdgePause(paused) => state.pause_edges(paused)?,
        Action::RemoveMember { key } => state.remove_member(&key)?,
        Action::PhoneRemote {
            workspace,
            key,
            name,
            reapprove,
        } => state.set_phone_remote(&workspace, key, name, reapprove)?,
        Action::MonitorResult { id, error } => state.monitor_result(source, id, error)?,
        Action::MonitorPrepared { id, error } => state.monitor_prepared(source, id, error)?,
        Action::ApproveInvite { .. } => bail!("Unexpected invitation response"),
        Action::Invite { .. }
        | Action::Manage { .. }
        | Action::Update { .. }
        | Action::Clipboard { .. } => {
            bail!("Direct workspace commands do not change replicated settings")
        }
    }
    Ok(())
}
