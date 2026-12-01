//! Shared device, edge, and display arrangement settings.

use super::{Key, Member, Workspace};
use crate::{
    group::layout::{self, Layout},
    workspace::{self, AudioLevel, Selection, devices},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub input: Selection,
    pub keyboard_enabled: bool,
    pub mouse_enabled: bool,
    pub audio: Selection,
    pub audio_enabled: bool,
    pub microphone: Selection,
    pub microphone_binding: Option<devices::Binding>,
    pub microphone_enabled: bool,
    pub microphone_level: AudioLevel,
    pub monitor_enabled: bool,
    pub edge: bool,
    pub edge_delay_ms: u16,
    pub edge_protect_corners: bool,
    pub clipboard_enabled: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self::from(&workspace::Shared::default())
    }
}
impl From<&workspace::Shared> for Settings {
    fn from(value: &workspace::Shared) -> Self {
        Self {
            input: value.input.clone(),
            keyboard_enabled: value.keyboard_enabled,
            mouse_enabled: value.mouse_enabled,
            audio: value.audio.clone(),
            audio_enabled: value.audio_enabled,
            microphone: value.microphone.clone(),
            microphone_binding: value.microphone_binding.clone(),
            microphone_enabled: value.microphone_enabled,
            microphone_level: value.microphone_level,
            monitor_enabled: value.monitor_enabled,
            edge: value.edge,
            edge_delay_ms: crate::edge::Policy::default().dwell_ms,
            edge_protect_corners: true,
            clipboard_enabled: false,
        }
    }
}
impl Settings {
    pub fn validate(&self, members: &BTreeMap<Key, Member>) -> Result<()> {
        crate::edge::Policy {
            dwell_ms: self.edge_delay_ms,
            protect_corners: self.edge_protect_corners,
            paused: false,
        }
        .validate()?;
        ensure!(
            self.microphone_level.volume <= 100,
            "Invalid microphone level"
        );
        for choice in [&self.input, &self.audio, &self.microphone] {
            if let Selection::Computer(key) = choice {
                ensure!(
                    members.contains_key(key),
                    "The selected computer is not in this workspace"
                );
            }
        }
        if let Some(binding) = &self.microphone_binding {
            ensure!(
                members.contains_key(&binding.computer),
                "Unknown microphone owner"
            );
            ensure!(
                !binding.device.is_empty()
                    && binding.device.len() <= 2048
                    && !binding.device.chars().any(char::is_control),
                "Invalid microphone binding"
            );
            if let Selection::Computer(selected) = &self.microphone {
                ensure!(
                    selected == &binding.computer,
                    "Microphone binding belongs to another computer"
                );
            }
        }
        Ok(())
    }
}

impl Workspace {
    pub fn pause_edges(&mut self, paused: bool) -> Result<()> {
        if self.edge_paused != paused {
            self.revision = self.next_revision()?;
            self.edge_policy_revision = self.revision;
            self.edge_paused = paused;
        }
        Ok(())
    }

    pub fn set_settings(&mut self, expected: u64, settings: Settings) -> Result<()> {
        ensure!(
            self.revision == expected,
            "Workspace settings changed. Review them and try again."
        );
        settings.validate(&self.members)?;
        ensure!(
            !self.switch_pending() || settings.monitor_enabled == self.settings.monitor_enabled,
            "The previous switch is still finishing. Wait for the monitor before switching again."
        );
        let previous = self.plan();
        if let Some(active) = &self.active_input
            && previous
                .input
                .as_ref()
                .is_some_and(|source| source != active)
        {
            let destination = self
                .members
                .get(active)
                .context("Active computer is unavailable")?;
            ensure!(
                settings.keyboard_enabled || destination.node.hardware.keyboard,
                "Return the shared keyboard before disabling it"
            );
            ensure!(
                settings.mouse_enabled || destination.node.hardware.mouse,
                "Return the shared mouse before disabling it"
            );
        }
        let revision = self.next_revision()?;
        if settings.edge != self.settings.edge
            || settings.edge_delay_ms != self.settings.edge_delay_ms
            || settings.edge_protect_corners != self.settings.edge_protect_corners
            || settings.mouse_enabled != self.settings.mouse_enabled
        {
            self.edge_policy_revision = revision;
        }
        self.settings = settings;
        self.revision = revision;
        Ok(())
    }
    pub fn set_layout(&mut self, expected: u64, mut value: Layout) -> Result<()> {
        ensure!(
            self.layout.revision == expected,
            "The display arrangement changed. Review it and try again."
        );
        ensure!(
            !self.switch_pending(),
            "Wait for the previous switch before saving the display arrangement"
        );
        layout::validate(self, &value)?;
        value.revision = expected
            .checked_add(1)
            .filter(|revision| *revision < u64::MAX)
            .context("Display arrangement revision exhausted")?;
        self.revision = self.next_revision()?;
        self.layout = value;
        Ok(())
    }
}
