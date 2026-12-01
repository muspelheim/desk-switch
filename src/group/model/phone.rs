//! Workspace-level phone approvals and their persisted record limits.

use super::{Key, MAX_PHONE_REMOTES, PHONE_WORKSPACE_CAPABILITY, Workspace, valid_key};
use anyhow::{Result, ensure};

const MAX_PHONE_RECORDS: usize = 64;

fn validate_phone_name(name: &str) -> Result<()> {
    ensure!(
        !name.trim().is_empty() && name.len() <= 256 && !name.chars().any(char::is_control),
        "Invalid phone name"
    );
    Ok(())
}

impl Workspace {
    pub fn phone_workspace_enabled(&self) -> bool {
        self.authority.is_some()
            && self.members.values().all(|member| {
                member
                    .node
                    .diagnostics
                    .logs
                    .iter()
                    .any(|line| line == PHONE_WORKSPACE_CAPABILITY)
            })
    }

    pub fn set_phone_remote(
        &mut self,
        workspace: &str,
        key: Key,
        name: Option<String>,
        reapprove: bool,
    ) -> Result<()> {
        ensure!(
            self.workspace_id() == workspace && self.phone_workspace_enabled(),
            "Workspace phone access is unavailable"
        );
        valid_key(&key)?;
        if let Some(name) = &name {
            validate_phone_name(name)?;
        }
        if self.phone_remotes.get(&key) == Some(&name) {
            return Ok(());
        }
        ensure!(
            name.is_none()
                || match self.phone_remotes.get(&key) {
                    None => !reapprove,
                    Some(None) => reapprove,
                    Some(Some(_)) => false,
                },
            "Phone approval changed; connect again"
        );
        ensure!(
            self.phone_remotes.contains_key(&key) || self.phone_remotes.len() < MAX_PHONE_RECORDS,
            "Too many workspace phone records"
        );
        ensure!(
            name.is_none() || self.phone_remotes.values().flatten().count() < MAX_PHONE_REMOTES,
            "Forget a phone before adding another remote"
        );
        let revision = self.next_revision()?;
        self.phone_remotes.insert(key, name);
        self.revision = revision;
        Ok(())
    }

    pub(super) fn validate_phone_remotes(&self) -> Result<()> {
        ensure!(
            self.phone_remotes.len() <= MAX_PHONE_RECORDS
                && self.phone_remotes.values().flatten().count() <= MAX_PHONE_REMOTES,
            "Too many workspace phone records"
        );
        for (key, name) in &self.phone_remotes {
            valid_key(key)?;
            if let Some(name) = name {
                validate_phone_name(name)?;
            }
        }
        Ok(())
    }
}
