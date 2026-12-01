//! Reserve, verify and publish the completed receiving bundle.
use super::{Binding, Receive};
use crate::group::file_transfer::{
    protocol::{self, Kind, Manifest},
    storage::{
        CHECKPOINT_LIMIT,
        confined::{
            directory, exists, open_file, private_builder, private_directory, read_json, regular,
            sync_dir, write_json,
        },
        integrity::{BUFFER, NO_CANCEL, cancelled, file_name, finished_hash, hash_prefix},
        source::SourceMetadata,
    },
};
use anyhow::{Context, Result, bail, ensure};
use cap_std::fs::Dir;
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::AtomicBool,
};

impl Receive {
    pub(super) fn completed_tree(&self) -> Result<Dir> {
        ensure!(
            self.owner.finished && !self.owner.cancelled,
            "The file transfer is not complete"
        );
        let name = self
            .owner
            .bundle
            .as_ref()
            .context("The completed receiving folder is missing")?;
        self.valid_bundle_name(name)?;
        let bundle = directory(&self.base, OsStr::new(name), false)?;
        private_directory(&bundle)?;
        ensure!(
            read_json::<Binding>(&bundle, "transfer.json", CHECKPOINT_LIMIT)? == self.owner.binding,
            "The receiving folder does not belong to this transfer"
        );
        directory(&bundle, OsStr::new("files"), false)
    }

    /// Supply a native virtual-file consumer with a read-only handle to one
    /// completed manifest entry. No caller-controlled path is accepted. Hash
    /// the pinned file again because the public finished copy is user-editable.
    pub fn open_verified(&self, index: usize) -> Result<std::fs::File> {
        self.open_verified_cancellable(index, &NO_CANCEL)
    }

    pub fn open_verified_cancellable(
        &self,
        index: usize,
        cancel: &AtomicBool,
    ) -> Result<std::fs::File> {
        cancelled(cancel)?;
        ensure!(
            self.owner.finished && !self.owner.cancelled,
            "The file transfer is not complete"
        );
        ensure!(
            self.manifest.digest()? == self.owner.binding.manifest,
            "The completed file manifest changed"
        );
        let entry = self
            .manifest
            .entries
            .get(index)
            .context("Unknown received file")?;
        let Kind::File { size, sha256 } = &entry.kind else {
            bail!("The requested entry is not a file");
        };
        let tree = self
            .finished_tree
            .as_ref()
            .context("The verified receiving folder is closed")?;
        let (parent, name) = path_parent(tree, &entry.path, false)?;
        let mut file = open_file(&parent, &name, false, false)?;
        let before = SourceMetadata::of(&regular(&file, true)?)?;
        ensure!(
            before.length == *size,
            "The completed transfer file changed"
        );
        ensure!(
            finished_hash(&hash_prefix(&mut file, *size, cancel)?) == *sha256,
            "The completed transfer file failed verification"
        );
        cancelled(cancel)?;
        let mut extra = [0];
        ensure!(
            file.read(&mut extra)? == 0,
            "The completed transfer file changed"
        );
        before.check(&regular(&file, true)?)?;
        before.check(&parent.symlink_metadata(&name)?)?;
        file.seek(SeekFrom::Start(0))?;
        cancelled(cancel)?;
        Ok(file.into_std())
    }

    pub(super) fn bundle(&mut self) -> Result<(String, Dir)> {
        if let Some(name) = &self.owner.bundle {
            self.valid_bundle_name(name)?;
            let bundle = directory(&self.base, OsStr::new(name), false)?;
            private_directory(&bundle)?;
            ensure!(
                read_json::<Binding>(&bundle, "transfer.json", CHECKPOINT_LIMIT)?
                    == self.owner.binding,
                "The receiving folder does not belong to this transfer"
            );
            return Ok((name.clone(), bundle));
        }
        let prefix = format!("Transfer {}", &self.manifest.id[..12]);
        for suffix in 0..10000 {
            let name = if suffix == 0 {
                prefix.clone()
            } else {
                format!("{prefix} ({suffix})")
            };
            match self.base.create_dir_with(&name, &private_builder()) {
                Ok(()) => {
                    let bundle = directory(&self.base, OsStr::new(&name), false)?;
                    write_json(&bundle, "transfer.json", &self.owner.binding)?;
                    self.owner.bundle = Some(name.clone());
                    self.persist()?;
                    sync_dir(&self.base)?;
                    return Ok((name, bundle));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
        }
        bail!("Could not choose an unused receiving folder")
    }

    pub(super) fn valid_bundle_name(&self, name: &str) -> Result<()> {
        protocol::valid_component(name)?;
        let prefix = format!("Transfer {}", &self.manifest.id[..12]);
        ensure!(
            name == prefix
                || name
                    .strip_prefix(&format!("{prefix} ("))
                    .and_then(|suffix| suffix.strip_suffix(')'))
                    .and_then(|suffix| suffix.parse::<u32>().ok())
                    .is_some_and(|suffix| (1..10000).contains(&suffix)),
            "The saved receiving folder name is invalid"
        );
        Ok(())
    }

    /// All verified roots appear together when `payload` is renamed into the
    /// exclusively reserved bundle. Existing Downloads content is never used as
    /// an extraction directory or opened for writing.
    #[cfg(test)]
    pub fn finish(&mut self) -> Result<Vec<PathBuf>> {
        self.finish_with_cancel(&NO_CANCEL)
    }

    pub fn finish_with_cancel(&mut self, cancel: &AtomicBool) -> Result<Vec<PathBuf>> {
        ensure!(!self.owner.cancelled, "The file transfer was cancelled");
        let (bundle_name, bundle) = self.bundle()?;
        let files = if exists(&bundle, "files")? {
            let files = directory(&bundle, OsStr::new("files"), false)?;
            // Once the atomic rename committed, cancellation must never remove
            // or abandon the user's verified files.
            verify_tree(&files, &self.manifest, &NO_CANCEL)?;
            files
        } else {
            cancelled(cancel)?;
            ensure!(
                !self.owner.finished,
                "The completed receiving folder is missing"
            );
            for index in 0..self.manifest.entries.len() {
                if let Kind::File { size, .. } = self.manifest.entries[index].kind {
                    ensure!(
                        self.position_with_cancel(index as u32, cancel)?.0 == size,
                        "The file transfer is not complete"
                    );
                }
            }
            let (stage, blobs) = self.active()?;
            if exists(stage, "payload")? {
                // This is our unfinished materialization, not a user folder.
                let payload = directory(stage, OsStr::new("payload"), false)?;
                private_directory(&payload)?;
                payload.remove_open_dir_all()?;
            }
            let payload = directory(stage, OsStr::new("payload"), true)?;
            materialize(&payload, blobs, &self.manifest, cancel)?;
            verify_tree(&payload, &self.manifest, cancel)?;
            sync_dir(&payload)?;
            drop(payload);
            cancelled(cancel)?;
            // `bundle` was created exclusively and has an ownership receipt;
            // directory replacement cannot overwrite a pre-existing file tree.
            ensure!(
                !exists(&bundle, "files")?,
                "The receiving folder is no longer empty"
            );
            stage.rename("payload", &bundle, "files")?;
            sync_dir(&bundle)?;
            sync_dir(stage)?;
            directory(&bundle, OsStr::new("files"), false)?
        };
        self.owner.finished = true;
        self.persist()?;
        self.finished_tree = Some(files);
        let paths = self
            .manifest
            .roots
            .iter()
            .map(|name| self.base_path.join(&bundle_name).join("files").join(name))
            .collect();
        // Keep only the small receipt for idempotent completion/restart; the
        // immutable public copy no longer shares storage with partial blobs.
        if let Some(blobs) = self.blobs.take() {
            let _ = blobs.remove_open_dir_all();
        }
        Ok(paths)
    }
}

fn path_parent(root: &Dir, path: &[String], create: bool) -> Result<(Dir, String)> {
    let (name, parents) = path
        .split_last()
        .context("An empty relative path cannot be transferred")?;
    let mut current = root.try_clone()?;
    for parent in parents {
        protocol::valid_component(parent)?;
        current = directory(&current, OsStr::new(parent), create)?;
    }
    protocol::valid_component(name)?;
    Ok((current, name.clone()))
}

pub(super) fn materialize(
    root: &Dir,
    blobs: &Dir,
    manifest: &Manifest,
    cancel: &AtomicBool,
) -> Result<()> {
    for (index, entry) in manifest.entries.iter().enumerate() {
        cancelled(cancel)?;
        let (parent, name) = path_parent(root, &entry.path, true)?;
        match &entry.kind {
            Kind::Directory => {
                directory(&parent, OsStr::new(&name), true)?;
            }
            Kind::File { size, sha256 } => {
                let mut source = open_file(blobs, file_name(index as u32), false, false)?;
                ensure!(
                    regular(&source, true)?.len() == *size,
                    "The verified transfer file has changed"
                );
                let mut target = open_file(&parent, &name, true, true)?;
                let mut hash = Sha256::new();
                let mut buffer = [0; BUFFER];
                let mut left = *size;
                while left != 0 {
                    cancelled(cancel)?;
                    let count = usize::try_from(left.min(BUFFER as u64))?;
                    source.read_exact(&mut buffer[..count])?;
                    hash.update(&buffer[..count]);
                    target.write_all(&buffer[..count])?;
                    left -= count as u64;
                }
                ensure!(
                    format!("{:x}", hash.finalize()) == *sha256,
                    "The verified transfer file has changed"
                );
                target.sync_all()?;
                sync_dir(&parent)?;
            }
        }
    }
    Ok(())
}

fn verify_tree(root: &Dir, manifest: &Manifest, cancel: &AtomicBool) -> Result<()> {
    for entry in &manifest.entries {
        cancelled(cancel)?;
        let (parent, name) = path_parent(root, &entry.path, false)?;
        match &entry.kind {
            Kind::Directory => {
                directory(&parent, OsStr::new(&name), false)?;
            }
            Kind::File { size, sha256 } => {
                let mut file = open_file(&parent, &name, false, false)?;
                ensure!(
                    regular(&file, true)?.len() == *size
                        && finished_hash(&hash_prefix(&mut file, *size, cancel)?) == *sha256,
                    "The completed transfer file failed verification"
                );
            }
        }
    }
    Ok(())
}
