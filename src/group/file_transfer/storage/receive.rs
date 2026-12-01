//! Receiver stage identity, lifetime, cancellation and ownership.
mod bundle;
mod chunks;
#[cfg(test)]
mod tests;

use super::{
    CHECKPOINT_LIMIT, FORMAT,
    confined::{
        absolute_directory, directory, exists, private_builder, private_directory, read_json,
        sync_dir, write_json, write_new,
    },
};
use crate::group::file_transfer::protocol::{MAX_MANIFEST, Manifest};
use anyhow::{Context, Result, bail, ensure};
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
struct Binding {
    format: u16,
    id: String,
    peer: String,
    workspace: String,
    manifest: String,
}

#[derive(Deserialize, Serialize)]
struct ReceiverOwner {
    binding: Binding,
    cancelled: bool,
    bundle: Option<String>,
    finished: bool,
}

pub(in crate::group::file_transfer) struct Receive {
    pub manifest: Manifest,
    base: Dir,
    base_path: PathBuf,
    stage: Option<Dir>,
    blobs: Option<Dir>,
    owner: ReceiverOwner,
    checked: BTreeMap<u32, (u64, Sha256)>,
    // Pin the tree that was actually verified, not a later path supplied by a
    // native clipboard consumer or a replaced public Downloads namespace.
    finished_tree: Option<Dir>,
}

impl Receive {
    pub fn is_complete(&self) -> bool {
        self.owner.finished
    }

    pub fn open(
        downloads: &Path,
        manifest: Manifest,
        peer: &str,
        workspace_id: &str,
    ) -> Result<Self> {
        manifest.validate()?;
        ensure!(
            !peer.is_empty()
                && peer.len() <= 256
                && !workspace_id.is_empty()
                && workspace_id.len() <= 256,
            "Invalid transfer membership binding"
        );
        let binding = Binding {
            format: FORMAT,
            id: manifest.id.clone(),
            peer: peer.into(),
            workspace: workspace_id.into(),
            manifest: manifest.digest()?,
        };
        let base = absolute_directory(downloads, true)?;
        let cancelled_name = format!(".cancelled-{}.json", manifest.id);
        if exists(&base, &cancelled_name)? {
            Self::cleanup_cancelled(downloads, &manifest, peer, workspace_id)?;
            bail!("The file transfer was cancelled");
        }
        let stage_name = format!(".partial-{}", manifest.id);
        let owner;
        let stage = match base.create_dir_with(&stage_name, &private_builder()) {
            Ok(()) => {
                let stage = directory(&base, OsStr::new(&stage_name), false)?;
                owner = ReceiverOwner {
                    binding,
                    cancelled: false,
                    bundle: None,
                    finished: false,
                };
                write_json(&stage, "owner.json", &owner)?;
                write_new(&stage, "manifest.json", &serde_json::to_vec(&manifest)?)?;
                sync_dir(&base)?;
                stage
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let stage = directory(&base, OsStr::new(&stage_name), false)?;
                private_directory(&stage)?;
                owner = read_json::<ReceiverOwner>(&stage, "owner.json", CHECKPOINT_LIMIT)?;
                ensure!(
                    owner.binding == binding,
                    "The saved transfer belongs to a different export or computer"
                );
                let saved: Manifest = read_json(&stage, "manifest.json", MAX_MANIFEST)?;
                ensure!(saved == manifest, "The saved transfer manifest has changed");
                ensure!(!owner.cancelled, "The file transfer was cancelled");
                stage
            }
            Err(error) => return Err(error.into()),
        };
        private_directory(&stage)?;
        let blobs = directory(&stage, OsStr::new("blobs"), true)?;
        let mut receive = Self {
            manifest,
            base,
            base_path: downloads.to_owned(),
            stage: Some(stage),
            blobs: Some(blobs),
            owner,
            checked: BTreeMap::new(),
            finished_tree: None,
        };
        if receive.owner.finished {
            receive.finished_tree = Some(receive.completed_tree()?);
        }
        Ok(receive)
    }

    fn active(&self) -> Result<(&Dir, &Dir)> {
        ensure!(!self.owner.cancelled, "The file transfer was cancelled");
        ensure!(
            !self.owner.finished,
            "The file transfer is already complete"
        );
        Ok((
            self.stage
                .as_ref()
                .context("The transfer storage is closed")?,
            self.blobs
                .as_ref()
                .context("The transfer storage is closed")?,
        ))
    }

    fn persist(&self) -> Result<()> {
        write_json(
            self.stage
                .as_ref()
                .context("The transfer storage is closed")?,
            "owner.json",
            &self.owner,
        )
    }

    /// The caller must have exclusive ownership: this is used only for the
    /// private native cache, never for a user-visible Downloads bundle.
    pub fn remove_cache(&mut self) -> Result<()> {
        // Drop every retained capability before removing the directories it
        // points at; Windows refuses to delete a tree with live child handles.
        self.stage = None;
        self.blobs = None;
        self.finished_tree = None;
        if let Some(name) = self.owner.bundle.clone() {
            self.valid_bundle_name(&name)?;
            if exists(&self.base, &name)? {
                let bundle = directory(&self.base, OsStr::new(&name), false)?;
                private_directory(&bundle)?;
                bundle.remove_open_dir_all()?;
            }
        }
        let stage_name = format!(".partial-{}", self.manifest.id);
        if exists(&self.base, &stage_name)? {
            let stage = directory(&self.base, OsStr::new(&stage_name), false)?;
            private_directory(&stage)?;
            stage.remove_open_dir_all()?;
        }
        sync_dir(&self.base)
    }

    pub fn cancel(&mut self) -> Result<()> {
        ensure!(
            !self.owner.finished,
            "Completed transfers cannot be cancelled"
        );
        let bundle = if let Some(name) = &self.owner.bundle {
            self.valid_bundle_name(name)?;
            if exists(&self.base, name)? {
                let bundle = directory(&self.base, OsStr::new(name), false)?;
                ensure!(
                    read_json::<Binding>(&bundle, "transfer.json", CHECKPOINT_LIMIT)?
                        == self.owner.binding,
                    "The receiving folder does not belong to this transfer"
                );
                // A crash immediately after atomic finalization must not turn
                // a later cancel into deletion of user-visible files.
                ensure!(
                    !exists(&bundle, "files")?,
                    "Completed transfers cannot be cancelled"
                );
                Some(bundle)
            } else {
                None
            }
        } else {
            None
        };
        let cancelled_name = format!(".cancelled-{}.json", self.manifest.id);
        if !exists(&self.base, &cancelled_name)? {
            write_new(
                &self.base,
                &cancelled_name,
                &serde_json::to_vec(&self.owner.binding)?,
            )?;
        } else {
            ensure!(
                read_json::<Binding>(&self.base, &cancelled_name, CHECKPOINT_LIMIT)?
                    == self.owner.binding,
                "The cancelled transfer belongs to another export"
            );
        }
        self.owner.cancelled = true;
        if self.stage.is_some() {
            self.persist()?;
        }
        // Commit the tombstone and cancellation receipt before destructive
        // cleanup. Restarted cleanup tolerates a reservation already removed.
        if let Some(bundle) = bundle {
            bundle.remove_open_dir_all()?;
        }
        self.checked.clear();
        drop(self.blobs.take());
        if let Some(stage) = self.stage.take() {
            stage.remove_open_dir_all()?;
        }
        sync_dir(&self.base)
    }

    /// Retry cleanup after a process exits between durable cancellation and
    /// removing its owned files. This never reopens a cancelled transfer for use.
    pub fn cleanup_cancelled(
        downloads: &Path,
        manifest: &Manifest,
        peer: &str,
        workspace_id: &str,
    ) -> Result<()> {
        manifest.validate()?;
        let binding = Binding {
            format: FORMAT,
            id: manifest.id.clone(),
            peer: peer.into(),
            workspace: workspace_id.into(),
            manifest: manifest.digest()?,
        };
        let base = absolute_directory(downloads, false)?;
        let name = format!(".cancelled-{}.json", manifest.id);
        ensure!(
            read_json::<Binding>(&base, &name, CHECKPOINT_LIMIT)? == binding,
            "The cancelled transfer belongs to another export"
        );
        let stage_name = format!(".partial-{}", manifest.id);
        if !exists(&base, &stage_name)? {
            return Ok(());
        }
        let stage = directory(&base, OsStr::new(&stage_name), false)?;
        private_directory(&stage)?;
        let owner: ReceiverOwner = read_json(&stage, "owner.json", CHECKPOINT_LIMIT)?;
        ensure!(
            owner.binding == binding
                && read_json::<Manifest>(&stage, "manifest.json", MAX_MANIFEST)? == *manifest,
            "The saved transfer belongs to a different export or computer"
        );
        let mut receive = Self {
            manifest: manifest.clone(),
            base,
            base_path: downloads.to_owned(),
            stage: Some(stage),
            blobs: None,
            owner,
            checked: BTreeMap::new(),
            finished_tree: None,
        };
        receive.cancel()
    }
}
