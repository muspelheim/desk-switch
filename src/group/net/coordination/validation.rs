//! Validates replicated workspace payloads before they enter the log.

use crate::group::{
    consensus::{Engine, HardState},
    model::{Authority, Workspace},
};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeSet;

fn validate_workspace_data(
    data: &[u8],
    workspace_id: &str,
    roster: Option<&BTreeSet<String>>,
) -> Result<Workspace> {
    let state: Workspace =
        serde_json::from_slice(data).context("Invalid replicated workspace data")?;
    state
        .validate()
        .context("Invalid replicated workspace data")?;
    ensure!(
        state.workspace_id() == workspace_id,
        "Replicated workspace identity changed"
    );
    if let Some(roster) = roster {
        ensure!(
            state.members.keys().cloned().collect::<BTreeSet<_>>() == *roster,
            "Replicated workspace membership does not match its committed configuration"
        );
    }
    Ok(state)
}

pub(super) fn validate_image(image: &HardState) -> Result<Workspace> {
    image.validate()?;
    ensure!(
        image.voted_for.is_none()
            && image.learners.is_empty()
            && image.entries.is_empty()
            && image.commit_index == image.snapshot_index,
        "A workspace bootstrap must contain only a committed snapshot"
    );
    validate_workspace_data(
        &image.snapshot,
        &image.workspace_id,
        Some(image.configuration.state_members()),
    )
}

pub(super) fn restore_workspace(engine: &Engine) -> Result<Workspace> {
    let (index, term, data) = engine.committed();
    let mut state: Workspace = serde_json::from_slice(data)?;
    // A proposal embeds the previous authority, and an election barrier can
    // commit the legacy snapshot as-is. Restore the actual committed stamp.
    state.authority = (index > 0).then(|| Authority {
        workspace_id: engine.hard_state().workspace_id.clone(),
        term,
        index,
    });
    Ok(state)
}

pub(super) fn validate_rpc_data(engine: &Engine, rpc: &crate::group::consensus::Rpc) -> Result<()> {
    use crate::group::consensus::Message;
    ensure!(
        rpc.workspace_id == engine.hard_state().workspace_id,
        "A different workspace sent a consensus message"
    );
    match &rpc.message {
        Message::Append {
            prev_index,
            prev_term,
            entries,
            ..
        } => {
            if entries.is_empty() {
                return Ok(());
            }
            let hard = engine.hard_state();
            let prefix_term = if *prev_index == hard.snapshot_index {
                Some(hard.snapshot_term)
            } else {
                hard.entries
                    .iter()
                    .find(|entry| entry.index == *prev_index)
                    .map(|entry| entry.term)
            };
            let mut roster = if prefix_term == Some(*prev_term) {
                let mut keys = validate_workspace_data(&hard.snapshot, &hard.workspace_id, None)?
                    .members
                    .into_keys()
                    .collect::<BTreeSet<_>>();
                for entry in hard
                    .entries
                    .iter()
                    .filter(|entry| entry.index <= *prev_index)
                {
                    if let Some(configuration) = &entry.configuration {
                        keys = configuration.state_members().clone();
                    }
                }
                Some(keys)
            } else {
                // The engine will NACK an unknown/mismatched prefix. Validate
                // payload shape now without inventing its missing roster.
                None
            };
            for entry in entries {
                if entry.barrier {
                    ensure!(
                        entry.data.is_empty() && entry.configuration.is_none(),
                        "Invalid workspace election barrier"
                    );
                    continue;
                }
                if let Some(configuration) = &entry.configuration {
                    roster = Some(configuration.state_members().clone());
                }
                validate_workspace_data(&entry.data, &rpc.workspace_id, roster.as_ref())?;
            }
        }
        Message::Snapshot {
            configuration,
            data,
            ..
        } => {
            validate_workspace_data(data, &rpc.workspace_id, Some(configuration.state_members()))?;
        }
        Message::StageJoint { entry, .. } => {
            ensure!(!entry.barrier, "Invalid membership seed barrier");
            let configuration = entry
                .configuration
                .as_ref()
                .context("A membership seed is missing its voter roster")?;
            validate_workspace_data(
                &entry.data,
                &rpc.workspace_id,
                Some(configuration.state_members()),
            )?;
        }
        _ => {}
    }
    Ok(())
}
