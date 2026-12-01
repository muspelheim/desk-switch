//! Durable, authenticated cancellation receipts for remote offers.
use super::{
    FORMAT,
    confined::{
        absolute_directory, directory, exists, missing, private_directory, read_json, write_new,
    },
};
use crate::group::file_transfer::protocol;
use anyhow::{Context, Result, ensure};
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{ffi::OsStr, path::Path, sync::Mutex};

const CANCELLATION_LIMIT: usize = 1024;
const MAX_CANCELLATIONS: usize = 65_536;
static CANCELLATIONS: Mutex<()> = Mutex::new(());

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct Cancellation {
    format: u16,
    workspace: String,
    peer: String,
    id: String,
}

fn cancellation(workspace: &str, peer: &str, id: &str) -> Result<(Cancellation, String)> {
    protocol::valid_id(id)?;
    crate::group::model::valid_key(peer)?;
    ensure!(
        !workspace.is_empty() && workspace.len() <= 256 && !workspace.chars().any(char::is_control),
        "Invalid file cancellation workspace"
    );
    let mut hash = Sha256::new();
    hash.update(b"Desk Switch file cancellation\0");
    for value in [workspace, peer, id] {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    Ok((
        Cancellation {
            format: FORMAT,
            workspace: workspace.into(),
            peer: peer.into(),
            id: id.into(),
        },
        format!("{:x}.json", hash.finalize()),
    ))
}

fn cancellation_directory(state_dir: &Path, create: bool) -> Result<Option<Dir>> {
    let mut current = match absolute_directory(state_dir, create) {
        Ok(directory) => directory,
        Err(error) if !create && missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    for name in ["file-transfer", "cancellations"] {
        current = match directory(&current, OsStr::new(name), create) {
            Ok(directory) => directory,
            Err(error) if !create && missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        private_directory(&current)?;
    }
    Ok(Some(current))
}

/// Persist cancellation of an authenticated export, including one whose offer
/// has not arrived yet. This grants no file read or receiving-stage authority.
pub(in crate::group::file_transfer) fn remember_cancel(
    state_dir: &Path,
    workspace: &str,
    peer: &str,
    id: &str,
) -> Result<()> {
    remember_cancel_with_limit(state_dir, workspace, peer, id, MAX_CANCELLATIONS)
}

fn remember_cancel_with_limit(
    state_dir: &Path,
    workspace: &str,
    peer: &str,
    id: &str,
    max: usize,
) -> Result<()> {
    ensure!(max > 0, "Invalid file cancellation history limit");
    let (binding, name) = cancellation(workspace, peer, id)?;
    let _guard = CANCELLATIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("File cancellation storage is unavailable"))?;
    let directory = cancellation_directory(state_dir, true)?
        .context("File cancellation storage is unavailable")?;
    if exists(&directory, &name)? {
        ensure!(
            read_json::<Cancellation>(&directory, &name, CANCELLATION_LIMIT)? == binding,
            "The saved cancellation belongs to a different export or computer"
        );
        return Ok(());
    }
    // Never evict a tombstone: an old in-flight offer must not revive merely
    // because its visible transfer history was pruned. Capacity failure remains
    // explicit and preserves every earlier cancellation.
    let mut count = 0;
    for entry in directory.entries()? {
        let _ = entry?;
        count += 1;
        ensure!(
            count < max,
            "The file cancellation history is full; no earlier cancellations were removed"
        );
    }
    let bytes = serde_json::to_vec(&binding)?;
    ensure!(
        bytes.len() <= CANCELLATION_LIMIT,
        "File cancellation metadata is too large"
    );
    write_new(&directory, &name, &bytes)
}

pub(in crate::group::file_transfer) fn was_cancelled(
    state_dir: &Path,
    workspace: &str,
    peer: &str,
    id: &str,
) -> Result<bool> {
    let (binding, name) = cancellation(workspace, peer, id)?;
    let _guard = CANCELLATIONS
        .lock()
        .map_err(|_| anyhow::anyhow!("File cancellation storage is unavailable"))?;
    let Some(directory) = cancellation_directory(state_dir, false)? else {
        return Ok(false);
    };
    if !exists(&directory, &name)? {
        return Ok(false);
    }
    ensure!(
        read_json::<Cancellation>(&directory, &name, CANCELLATION_LIMIT)? == binding,
        "The saved cancellation belongs to a different export or computer"
    );
    Ok(true)
}

#[cfg(test)]
mod tests;
