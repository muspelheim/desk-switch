//! Computer inventory, compatibility, and revision-checked preferences.

use super::{Workspace, valid_key};
use crate::{
    compatibility::Version,
    workspace::{AudioLevel, Node, Selection, devices},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct MemberPreferences {
    pub devices: devices::Choices,
    pub audio: AudioLevel,
    pub output: Option<AudioLevel>,
}
impl Default for MemberPreferences {
    fn default() -> Self {
        Self {
            devices: Default::default(),
            audio: AudioLevel {
                volume: 50,
                muted: false,
            },
            output: None,
        }
    }
}
impl MemberPreferences {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.audio.volume <= 100, "Invalid relative audio level");
        ensure!(
            self.output.is_none_or(|level| level.volume <= 100),
            "Invalid system audio level"
        );
        for id in [
            &self.devices.keyboard,
            &self.devices.mouse,
            &self.devices.speaker,
            &self.devices.microphone,
            &self.devices.microphone_bridge,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                !id.is_empty() && id.len() <= 2048 && !id.chars().any(char::is_control),
                "Invalid device selection"
            );
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Member {
    pub node: Node,
    pub address: SocketAddr,
    pub online: bool,
    pub native_output: Option<AudioLevel>,
    pub preferences: MemberPreferences,
    #[serde(default)]
    pub input_ready: u64,
}
impl Member {
    pub fn validate(&self, hub: &str) -> Result<()> {
        valid_key(&self.node.key)?;
        self.preferences.validate()?;
        ensure!(
            self.native_output.is_none_or(|level| level.volume <= 100),
            "Invalid system volume"
        );
        ensure!(
            self.address.port() != 0
                && !self.address.ip().is_unspecified()
                && !self.address.ip().is_multicast(),
            "Invalid computer address"
        );
        // The legacy node validator also checks inventories, errors and application
        // preferences. Global settings travel separately, never as a per-PC claim.
        let mut node = self.node.clone();
        node.shared = Default::default();
        let fallback = if node.key == "ff".repeat(32) {
            "ee".repeat(32)
        } else {
            "ff".repeat(32)
        };
        let other = if hub != node.key { hub } else { &fallback };
        node.validate(other, &self.node.key)?;
        Ok(())
    }
    pub fn compatible(&self) -> bool {
        self.online
            && self
                .node
                .version
                .as_ref()
                .is_some_and(|version| Version::current().require(Some(version)).is_ok())
    }
}

impl Workspace {
    pub fn remove_member(&mut self, key: &str) -> Result<()> {
        ensure!(key != self.hub, "The coordinator cannot remove itself");
        ensure!(self.members.contains_key(key), "Unknown computer");
        ensure!(
            !self.switch_pending(),
            "Wait for the monitor switch to finish"
        );
        let revision = self.next_revision()?;
        if self.layout.positions.contains_key(key) {
            self.layout.revision = self
                .layout
                .revision
                .checked_add(1)
                .filter(|revision| *revision < u64::MAX)
                .context("Display arrangement revision exhausted")?;
            self.layout.positions.remove(key);
        }
        let borrowed_source = self.plan().input.as_deref() == Some(key)
            || matches!(&self.settings.input, Selection::Computer(source) if source == key);
        self.members.remove(key);
        for selection in [
            &mut self.settings.input,
            &mut self.settings.audio,
            &mut self.settings.microphone,
        ] {
            if matches!(selection, Selection::Computer(computer) if computer == key) {
                *selection = Selection::Auto;
            }
        }
        if self
            .settings
            .microphone_binding
            .as_ref()
            .is_some_and(|binding| binding.computer == key)
        {
            self.settings.microphone_enabled = false;
            self.settings.microphone_binding = None;
        }
        for monitor in [&mut self.active_monitor, &mut self.confirmed_monitor] {
            if monitor.as_deref() == Some(key) {
                *monitor = None;
            }
        }
        if self
            .monitor_command
            .as_ref()
            .is_some_and(|command| command.writer == key || command.destination == key)
        {
            self.monitor_command = None;
        }
        if borrowed_source || self.active_input.as_deref() == Some(key) {
            self.return_input()?;
        } else if self.input_intent.as_deref() == Some(key) {
            self.input_intent = self.active_input.clone();
        }
        self.revision = revision;
        self.validate()
    }

    pub fn set_member(
        &mut self,
        key: &str,
        expected: &MemberPreferences,
        preferences: MemberPreferences,
    ) -> Result<()> {
        preferences.validate()?;
        let revision = self.next_revision()?;
        let member = self
            .members
            .get_mut(key)
            .context("The computer is no longer in this workspace")?;
        ensure!(
            &member.preferences == expected,
            "Device preferences changed. Review them and try again."
        );
        member.preferences = preferences;
        self.revision = revision;
        Ok(())
    }
    pub fn update_node(
        &mut self,
        key: &str,
        mut node: Node,
        native: Option<AudioLevel>,
        ready: u64,
    ) -> Result<()> {
        ensure!(key == node.key, "Computer identity mismatch");
        ensure!(ready <= self.activation, "Invalid monitor acknowledgement");
        ensure!(
            native.is_none_or(|level| level.volume <= 100),
            "Invalid system volume"
        );
        let mut member = self.members.get(key).context("Unknown computer")?.clone();
        let monitor_binding_changed = member.node.monitor.enabled != node.monitor.enabled
            || member.node.monitor.id != node.monitor.id
            || member.node.monitor.input != node.monitor.input;
        // Monitor completion belongs to the authenticated command executor.
        // Ordinary Node snapshots cannot grant readiness or erase its failure.
        if let Some(command) = &self.monitor_command {
            if command.destination == key {
                node.monitor_error = command
                    .result
                    .as_ref()
                    .and_then(|result| result.error.clone())
                    .or_else(|| command.interrupted.clone());
            }
        } else if self.active_input.as_deref() == Some(key) {
            node.monitor_error = member.node.monitor_error.clone();
        }
        member.node = node;
        if let Some(native) = native {
            member.native_output = Some(native);
        }
        member.validate(&self.hub)?;
        self.members.insert(key.into(), member);
        if monitor_binding_changed {
            self.confirmed_monitor = None;
        }
        Ok(())
    }
}
