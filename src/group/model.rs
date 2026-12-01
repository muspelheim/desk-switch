//! A workspace contains independently managed PCs, with one active input target.
//! Audio fans in to the chosen listening PC; the microphone fans out to receivers.

mod members;
mod monitor;
mod phone;
mod routing;
mod settings;
mod switching;
#[cfg(test)]
pub(crate) mod tests;

use super::layout::{DisplayTarget, Layout};
use crate::config;
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use members::{Member, MemberPreferences};
pub use monitor::MonitorCommand;
pub(crate) use routing::Plan;
pub use settings::Settings;

pub type Key = String;
pub const PORT: u16 = 45880;
pub const PROTOCOL: u16 = 3;

pub fn valid_key(key: &str) -> Result<()> {
    ensure!(
        key.len() == 64
            && key
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "Invalid computer identity"
    );
    ensure!(config::key(key)? != [0; 32], "Invalid computer identity");
    Ok(())
}

pub const PHONE_WORKSPACE_CAPABILITY: &str = "Phone remote workspace: 1";
pub const MAX_PHONE_REMOTES: usize = 16;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Authority {
    pub workspace_id: Key,
    pub term: u64,
    pub index: u64,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Workspace {
    pub hub: Key,
    #[serde(default)]
    pub authority: Option<Authority>,
    pub revision: u64,
    pub settings: Settings,
    #[serde(default)]
    pub edge_paused: bool,
    #[serde(default)]
    pub edge_policy_revision: u64,
    pub members: BTreeMap<Key, Member>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub phone_remotes: BTreeMap<Key, Option<String>>,
    pub active_input: Option<Key>,
    #[serde(default)]
    pub input_intent: Option<Key>,
    #[serde(default)]
    pub input_request: u64,
    #[serde(default)]
    pub active_input_entry: Option<u16>,
    #[serde(default)]
    pub activation: u64,
    pub active_monitor: Option<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_monitor: Option<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monitor_command: Option<MonitorCommand>,
    #[serde(default)]
    pub layout: Layout,
    #[serde(default)]
    pub active_display: Option<DisplayTarget>,
    #[serde(default)]
    pub display_entry: Option<crate::edge::Entry>,
}

impl Workspace {
    pub fn workspace_id(&self) -> &str {
        self.authority
            .as_ref()
            .map(|authority| authority.workspace_id.as_str())
            .unwrap_or(&self.hub)
    }

    fn next_revision(&self) -> Result<u64> {
        self.revision
            .checked_add(1)
            .filter(|value| *value < u64::MAX)
            .context("Workspace revision exhausted")
    }
    pub fn validate(&self) -> Result<()> {
        if let Some(authority) = &self.authority {
            valid_key(&authority.workspace_id)?;
            ensure!(
                authority.term > 0 && authority.index > 0,
                "Invalid workspace authority"
            );
        }
        self.layout.validate_shape()?;
        self.validate_phone_remotes()?;
        ensure!(
            self.edge_policy_revision <= self.revision,
            "Invalid edge policy revision"
        );
        ensure!(
            self.input_request <= self.activation,
            "Invalid input request"
        );
        if let Some(target) = &self.active_display {
            ensure!(
                self.members.contains_key(target.computer())
                    && self.active_input.as_deref() == Some(target.computer()),
                "Invalid active display target"
            );
        }
        if let Some(entry) = self.display_entry {
            entry.validate()?;
        }
        valid_key(&self.hub)?;
        ensure!(
            self.members.contains_key(&self.hub),
            "The workspace controller is missing"
        );
        ensure!(self.revision < u64::MAX, "Workspace revision exhausted");
        for (key, member) in &self.members {
            ensure!(*key == member.node.key, "Computer identity mismatch");
            member.validate(&self.hub)?;
            ensure!(
                member.input_ready <= self.activation,
                "Invalid monitor acknowledgement"
            );
        }
        for key in [
            &self.active_input,
            &self.input_intent,
            &self.active_monitor,
            &self.confirmed_monitor,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(self.members.contains_key(key), "Unknown active computer");
        }
        self.validate_monitor_command()?;
        self.settings.validate(&self.members)
    }
}
