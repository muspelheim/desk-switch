//! Pending monitor commands and preparation, completion, and expiry rules.

use super::{Key, Member, Workspace};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MonitorResult {
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct MonitorCommand {
    pub id: u64,
    pub writer: Key,
    pub destination: Key,
    pub connection: String,
    pub input: u16,
    pub deadline_ms: u64,
    #[serde(default)]
    pub prepared: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_input: Option<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interrupted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<MonitorResult>,
}

fn monitor_message(error: &str) -> Result<()> {
    ensure!(
        error.len() <= 2048 && !error.chars().any(char::is_control),
        "Invalid monitor result"
    );
    Ok(())
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}

impl Workspace {
    pub(super) fn validate_monitor_command(&self) -> Result<()> {
        if let Some(command) = &self.monitor_command {
            ensure!(
                command.id > 0
                    && command.id <= self.activation
                    && command.input != 0
                    && command.deadline_ms > 0,
                "Invalid monitor command"
            );
            ensure!(
                !command.connection.is_empty()
                    && command.connection.len() <= 1024
                    && !command.connection.chars().any(char::is_control),
                "Invalid monitor command connection"
            );
            ensure!(
                self.members.contains_key(&command.writer)
                    && self.members.contains_key(&command.destination),
                "Unknown monitor command participant"
            );
            if command.result.is_none() {
                ensure!(
                    command.id == self.activation
                        && self.active_input.as_ref() == Some(&command.destination),
                    "Stale pending monitor command"
                );
            }
            for error in [
                command.interrupted.as_ref(),
                command
                    .result
                    .as_ref()
                    .and_then(|result| result.error.as_ref()),
            ]
            .into_iter()
            .flatten()
            {
                monitor_message(error)?;
            }
        }
        Ok(())
    }

    /// An interrupted writer must acknowledge cancellation before another PC is
    /// allowed to issue a physical command, even if its connection is offline.
    pub fn switch_pending(&self) -> bool {
        self.monitor_command
            .as_ref()
            .is_some_and(|command| command.result.is_none())
    }

    pub fn monitor_prepared(
        &mut self,
        destination: &str,
        id: u64,
        error: Option<String>,
    ) -> Result<()> {
        if let Some(error) = &error {
            monitor_message(error)?;
        }
        let command = self
            .monitor_command
            .as_mut()
            .context("No monitor command is pending")?;
        ensure!(
            command.destination == destination && command.id == id,
            "Unexpected monitor preparation acknowledgement"
        );
        if command.result.is_some() || command.interrupted.is_some() || command.prepared {
            return Ok(());
        }
        if let Some(error) = error {
            // The source has not written anything: keep the previously selected input.
            self.members
                .get_mut(destination)
                .unwrap()
                .node
                .monitor_error = Some(error.clone());
            self.members.get_mut(destination).unwrap().input_ready = id;
            command.result = Some(MonitorResult { error: Some(error) });
            self.active_input = command
                .previous_input
                .clone()
                .filter(|key| self.members.get(key).is_some_and(Member::compatible));
            self.active_input_entry = None;
            self.active_display = None;
            self.display_entry = None;
            self.active_monitor = self.confirmed_monitor.clone();
            if let Some(member) = self
                .active_input
                .as_ref()
                .and_then(|key| self.members.get_mut(key))
            {
                member.input_ready = id;
            }
        } else {
            command.prepared = true;
        }
        Ok(())
    }

    pub fn monitor_result(&mut self, writer: &str, id: u64, error: Option<String>) -> Result<()> {
        if let Some(error) = &error {
            monitor_message(error)?;
        }
        ensure!(
            self.members.contains_key(writer) && id > 0 && id <= self.activation,
            "Unexpected monitor command result"
        );
        if id < self.activation
            && self
                .monitor_command
                .as_ref()
                .is_none_or(|command| command.id != id)
        {
            // An authenticated acknowledgement may still be queued after a
            // return/new request. It cannot change a later command's state.
            return Ok(());
        }
        let command = self
            .monitor_command
            .as_ref()
            .context("No monitor command is pending")?;
        ensure!(
            command.writer == writer && command.id == id,
            "Unexpected monitor command result"
        );
        ensure!(
            command.prepared || error.is_some() || command.interrupted.is_some(),
            "The destination display has not been prepared"
        );
        let error = if let Some(interrupted) = &command.interrupted {
            Some(error.unwrap_or_else(|| interrupted.clone()))
        } else {
            error
        };
        if let Some(result) = &command.result {
            ensure!(
                result.error == error,
                "Monitor command already completed with another result"
            );
            return Ok(());
        }
        let destination = command.destination.clone();
        self.confirmed_monitor = error.is_none().then(|| destination.clone());
        let member = self.members.get_mut(&destination).unwrap();
        member.node.monitor_error = error.clone();
        member.input_ready = id;
        self.monitor_command.as_mut().unwrap().result = Some(MonitorResult { error });
        Ok(())
    }
    pub fn expire_monitor(&mut self) {
        if let Some(command) = &mut self.monitor_command
            && command.result.is_none()
            && command.interrupted.is_none()
            && now_ms() >= command.deadline_ms
        {
            let error="Monitor command timed out. Waiting for its writer to confirm cancellation; no retry was sent.".to_owned();
            command.interrupted = Some(error.clone());
            self.confirmed_monitor = None;
            self.members
                .get_mut(&command.destination)
                .unwrap()
                .node
                .monitor_error = Some(error);
        }
    }

    pub fn monitor_input(&self, destination: &str) -> Result<u16> {
        ensure!(self.settings.monitor_enabled, "Shared monitor is off");
        let member = self.members.get(destination).context("Unknown computer")?;
        ensure!(
            member.compatible(),
            "The destination is offline or needs an update"
        );
        ensure!(
            member.node.monitor.enabled,
            "Remember the destination's monitor connection first"
        );
        let input = member
            .node
            .monitor
            .input
            .filter(|input| *input != 0)
            .context("Remember the destination's monitor connection first")?;
        ensure!(
            !self
                .members
                .values()
                .any(|other| other.node.key != destination
                    && other.node.monitor.enabled
                    && other.node.monitor.input == Some(input)),
            "Two computers have the same saved monitor input"
        );
        Ok(input)
    }
}
