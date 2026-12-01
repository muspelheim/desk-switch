//! Prepare and serve immutable exports owned by this application.
#[cfg(test)]
use super::integrity::NO_CANCEL;
use super::{
    CHECKPOINT_LIMIT, FORMAT,
    confined::{
        absolute_directory, directory, exists, missing, open_file, private_builder,
        private_directory, read_json, regular, sync_dir, write_json, write_new,
    },
    integrity::{BUFFER, cancelled, file_name, finished_hash, hash_prefix},
    source::{
        SourceEntry, SourceSelection, charge_entry, check_source_children, check_source_entry,
    },
};
use crate::group::file_transfer::protocol::{
    self, CHUNK, Entry, Kind, MAX_ENTRIES, MAX_MANIFEST, MAX_TOTAL, Manifest,
};
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, File};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsStr,
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::atomic::AtomicBool,
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreparationOwner {
    format: u16,
    id: String,
    purpose: String,
}

#[derive(Serialize, Deserialize)]
struct ExportOwner {
    format: u16,
    id: String,
    digest: String,
}

pub(crate) struct Export {
    pub manifest: Manifest,
    // Keep the owned directory pinned for the lifetime of this export. In
    // particular, Windows must not allow its namespace to be replaced mid-read.
    _root: Dir,
    blobs: Dir,
}

impl Export {
    /// Garbage-collect an owned, terminal export without reopening all of its
    /// data files. Only metadata grants deletion authority; recursive unlink
    /// stays inside the already opened directory and never follows child links.
    pub fn discard(state_dir: &Path, id: &str) -> Result<()> {
        protocol::valid_id(id)?;
        let state = match absolute_directory(state_dir, false) {
            Ok(state) => state,
            Err(error) if missing(&error) => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut parent = state;
        let mut containing = None;
        for (index, name) in ["file-transfer", "exports", id].into_iter().enumerate() {
            if index == 2 {
                containing = Some(parent.try_clone()?);
            }
            parent = match directory(&parent, OsStr::new(name), false) {
                Ok(child) => child,
                Err(error) if missing(&error) => return Ok(()),
                Err(error) => return Err(error),
            };
            private_directory(&parent)?;
        }
        if exists(&parent, "preparing.json")? {
            let owner: PreparationOwner = read_json(&parent, "preparing.json", CHECKPOINT_LIMIT)?;
            ensure!(
                owner.format == FORMAT
                    && owner.id == id
                    && owner.purpose == "desk-switch-export-preparation",
                "The unfinished export ownership marker is invalid"
            );
        } else {
            let manifest: Manifest = read_json(&parent, "manifest.json", MAX_MANIFEST)?;
            manifest.validate()?;
            let owner: ExportOwner = read_json(&parent, "owner.json", CHECKPOINT_LIMIT)?;
            ensure!(
                owner.format == FORMAT
                    && owner.id == id
                    && manifest.id == id
                    && owner.digest == manifest.digest()?,
                "The saved export does not match its manifest"
            );
        }
        parent.remove_open_dir_all()?;
        if let Some(containing) = containing {
            sync_dir(&containing)?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn prepare(
        state_dir: &Path,
        id: &str,
        paths: &[PathBuf],
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<Self> {
        Self::prepare_with_limit(state_dir, id, paths, MAX_TOTAL, cancel, progress)
    }

    /// The service serializes preparations and subtracts existing exports from
    /// its workspace spool budget before calling this method.
    pub fn prepare_with_limit(
        state_dir: &Path,
        id: &str,
        paths: &[PathBuf],
        max_bytes: u64,
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<Self> {
        SourceSelection::capture(paths, cancel)?.prepare(state_dir, id, max_bytes, cancel, progress)
    }

    fn prepare_selection(
        state_dir: &Path,
        id: &str,
        selection: &SourceSelection,
        max_bytes: u64,
        cancel: &AtomicBool,
        mut progress: impl FnMut(u64),
    ) -> Result<Self> {
        cancelled(cancel)?;
        ensure!(
            max_bytes <= MAX_TOTAL,
            "Invalid file transfer storage budget"
        );
        protocol::valid_id(id)?;
        selection.description.validate()?;
        ensure!(
            selection.description == selection.captured_description,
            "The copied file selection metadata changed"
        );
        ensure!(
            selection.description.total <= max_bytes,
            "The transfer exceeds the available file sharing storage budget"
        );
        let mut source_pins = Vec::with_capacity(selection.roots.len());
        for source in &selection.roots {
            cancelled(cancel)?;
            let pins = source.pin_for_read()?;
            check_source_entry(&pins.0, &source.entry, pins.1.as_ref(), cancel)?;
            source_pins.push(pins);
        }
        let state = absolute_directory(state_dir, true)?;
        let transfer = directory(&state, OsStr::new("file-transfer"), true)?;
        private_directory(&transfer)?;
        let exports = directory(&transfer, OsStr::new("exports"), true)?;
        private_directory(&exports)?;
        // Never reuse a partially prepared or independently created directory.
        exports.create_dir_with(id, &private_builder())?;
        let root = exports.open_dir_nofollow(id)?;
        private_directory(&root)?;
        let result = (|| {
            // Commit deletion authority before storing any copied source bytes.
            // A process restart can then remove an interrupted preparation
            // without treating an arbitrary pre-existing folder as our own.
            write_new(
                &root,
                "preparing.json",
                &serde_json::to_vec(&PreparationOwner {
                    format: FORMAT,
                    id: id.into(),
                    purpose: "desk-switch-export-preparation".into(),
                })?,
            )?;
            sync_dir(&exports)?;
            let blobs = directory(&root, OsStr::new("blobs"), true)?;
            let mut manifest = Manifest {
                version: FORMAT,
                id: id.into(),
                name: String::new(),
                roots: Vec::new(),
                entries: Vec::new(),
                total: 0,
            };
            // Reserve the fixed envelope and display-name budget. Charge each
            // serialized entry before copying its bytes, rather than allowing a
            // large local directory to build an oversized manifest in memory.
            let mut metadata_bytes = 1024_usize;
            for (source, (source_parent, source_directory)) in
                selection.roots.iter().zip(&source_pins)
            {
                cancelled(cancel)?;
                source.check_binding()?;
                let candidate = &source.entry.path[0];
                metadata_bytes += serde_json::to_vec(&candidate)?.len() + 1;
                ensure!(
                    metadata_bytes <= MAX_MANIFEST,
                    "Transfer metadata is too large"
                );
                snapshot_entry(
                    source_parent,
                    &source.entry,
                    source_directory.as_ref(),
                    &blobs,
                    &mut manifest,
                    &mut SnapshotControl {
                        metadata_bytes: &mut metadata_bytes,
                        max_bytes,
                        cancel,
                        progress: &mut progress,
                    },
                )?;
                source.check_binding()?;
                manifest.roots.push(candidate.clone());
            }
            manifest.name = if manifest.roots.len() == 1 {
                manifest.roots[0].clone()
            } else {
                format!("{} items", manifest.roots.len())
            };
            manifest.validate()?;
            ensure!(
                manifest.description() == selection.description,
                "The copied file selection changed before the transfer"
            );
            for (source, (source_parent, source_directory)) in
                selection.roots.iter().zip(&source_pins)
            {
                source.check_binding()?;
                check_source_entry(
                    source_parent,
                    &source.entry,
                    source_directory.as_ref(),
                    cancel,
                )?;
            }
            cancelled(cancel)?;
            sync_dir(&blobs)?;
            let encoded = serde_json::to_vec(&manifest)?;
            ensure!(
                encoded.len() <= MAX_MANIFEST,
                "Transfer metadata is too large"
            );
            write_new(&root, "manifest.json", &encoded)?;
            write_json(
                &root,
                "owner.json",
                &ExportOwner {
                    format: FORMAT,
                    id: id.into(),
                    digest: manifest.digest()?,
                },
            )?;
            root.remove_file("preparing.json")?;
            sync_dir(&root)?;
            sync_dir(&exports)?;
            Ok::<_, anyhow::Error>((manifest, blobs))
        })();
        match result {
            Ok((manifest, blobs)) => Ok(Self {
                manifest,
                _root: root,
                blobs,
            }),
            Err(error) => {
                // `root` is the directory just created by this call. No
                // path received from a peer participates in cleanup.
                let _ = root.remove_open_dir_all();
                Err(error)
            }
        }
    }

    pub fn load(state_dir: &Path, id: &str) -> Result<Self> {
        protocol::valid_id(id)?;
        let state = absolute_directory(state_dir, false)?;
        let transfer = directory(&state, OsStr::new("file-transfer"), false)?;
        private_directory(&transfer)?;
        let exports = directory(&transfer, OsStr::new("exports"), false)?;
        private_directory(&exports)?;
        let root = directory(&exports, OsStr::new(id), false)?;
        private_directory(&root)?;
        let manifest: Manifest = read_json(&root, "manifest.json", MAX_MANIFEST)?;
        manifest.validate()?;
        let owner: ExportOwner = read_json(&root, "owner.json", CHECKPOINT_LIMIT)?;
        ensure!(
            owner.format == FORMAT
                && owner.id == id
                && manifest.id == id
                && owner.digest == manifest.digest()?,
            "The saved export does not match its manifest"
        );
        let blobs = directory(&root, OsStr::new("blobs"), false)?;
        for (index, entry) in manifest.entries.iter().enumerate() {
            if let Kind::File { size, .. } = &entry.kind {
                let file = open_file(&blobs, file_name(index as u32), false, false)?;
                ensure!(
                    regular(&file, true)?.len() == *size,
                    "The saved export has changed"
                );
            }
        }
        Ok(Self {
            manifest,
            _root: root,
            blobs,
        })
    }

    fn file(&self, index: u32) -> Result<(File, u64)> {
        let entry = self
            .manifest
            .entries
            .get(index as usize)
            .context("Unknown exported file")?;
        let Kind::File { size, .. } = &entry.kind else {
            bail!("The requested entry is not a file");
        };
        let file = open_file(&self.blobs, file_name(index), false, false)?;
        ensure!(
            regular(&file, true)?.len() == *size,
            "The saved export has changed"
        );
        Ok((file, *size))
    }

    pub fn read(&self, index: u32, offset: u64, limit: usize) -> Result<Vec<u8>> {
        ensure!((1..=CHUNK).contains(&limit), "Invalid transfer chunk size");
        let (mut file, size) = self.file(index)?;
        ensure!(offset <= size, "Invalid exported file offset");
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0; usize::try_from((size - offset).min(limit as u64))?];
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    #[cfg(test)]
    pub fn prefix(&self, index: u32, length: u64) -> Result<String> {
        self.prefix_with_cancel(index, length, &NO_CANCEL)
    }

    pub fn prefix_with_cancel(
        &self,
        index: u32,
        length: u64,
        cancel: &AtomicBool,
    ) -> Result<String> {
        cancelled(cancel)?;
        let (mut file, size) = self.file(index)?;
        ensure!(length <= size, "Invalid exported file offset");
        Ok(finished_hash(&hash_prefix(&mut file, length, cancel)?))
    }
}

struct SnapshotControl<'a> {
    metadata_bytes: &'a mut usize,
    max_bytes: u64,
    cancel: &'a AtomicBool,
    progress: &'a mut dyn FnMut(u64),
}

fn snapshot_entry(
    source: &Dir,
    selected: &SourceEntry,
    pinned: Option<&Dir>,
    blobs: &Dir,
    manifest: &mut Manifest,
    control: &mut SnapshotControl<'_>,
) -> Result<()> {
    cancelled(control.cancel)?;
    let name = &selected.name;
    let path = &selected.path;
    ensure!(
        path.len() <= 64 && manifest.entries.len() < MAX_ENTRIES,
        "The transfer contains too many files or nested folders"
    );
    ensure!(
        path.iter().map(String::len).sum::<usize>() + path.len() <= 4096,
        "The file transfer path is too deep or too long"
    );
    let metadata = source.symlink_metadata(name)?;
    selected.metadata.check(&metadata)?;
    if metadata.is_dir() {
        let child = match pinned {
            Some(directory) => directory.try_clone()?,
            None => source.open_dir_nofollow(name)?,
        };
        selected.metadata.check(&child.dir_metadata()?)?;
        check_source_children(&child, &selected.children, control.cancel)?;
        let entry = Entry {
            path: path.clone(),
            kind: Kind::Directory,
        };
        charge_entry(&entry, control.metadata_bytes)?;
        manifest.entries.push(entry);
        // Use the captured order, rather than trusting a later filesystem
        // enumeration to preserve the manifest's numeric entry identities.
        for entry in &selected.children {
            snapshot_entry(&child, entry, None, blobs, manifest, control)?;
        }
        check_source_children(&child, &selected.children, control.cancel)?;
        selected.metadata.check(&child.dir_metadata()?)?;
        selected.metadata.check(&source.symlink_metadata(name)?)?;
        return Ok(());
    }
    ensure!(
        metadata.is_file(),
        "Only regular files and folders can be transferred"
    );
    let mut file = open_file(source, name, false, false)?;
    let before = regular(&file, false)?;
    selected.metadata.check(&before)?;
    let size = before.len();
    ensure!(
        manifest
            .total
            .checked_add(size)
            .is_some_and(|total| total <= control.max_bytes),
        "The transfer exceeds the available file sharing storage budget"
    );
    let mut entry = Entry {
        path: path.clone(),
        kind: Kind::File {
            size,
            sha256: "0".repeat(64),
        },
    };
    charge_entry(&entry, control.metadata_bytes)?;
    let mut target = open_file(blobs, file_name(manifest.entries.len() as u32), true, true)?;
    let mut hash = Sha256::new();
    let mut buffer = [0; BUFFER];
    let mut count = 0_u64;
    while count < size {
        cancelled(control.cancel)?;
        let length = usize::try_from((size - count).min(BUFFER as u64))?;
        file.read_exact(&mut buffer[..length])
            .context("A source file changed while preparing the transfer")?;
        target.write_all(&buffer[..length])?;
        hash.update(&buffer[..length]);
        count += length as u64;
        (control.progress)(manifest.total + count);
    }
    let mut extra = [0];
    ensure!(
        file.read(&mut extra)? == 0,
        "A source file changed while preparing the transfer"
    );
    let after = regular(&file, false)?;
    selected.metadata.check(&after)?;
    selected.metadata.check(&source.symlink_metadata(name)?)?;
    target.sync_all()?;
    manifest.total += size;
    entry.kind = Kind::File {
        size,
        sha256: format!("{:x}", hash.finalize()),
    };
    manifest.entries.push(entry);
    Ok(())
}

impl SourceSelection {
    /// Read and spool the selected bytes only after a receiver demands them.
    /// The same captured identities are checked around every source read.
    pub fn prepare(
        &self,
        state_dir: &Path,
        id: &str,
        max_bytes: u64,
        cancel: &AtomicBool,
        progress: impl FnMut(u64),
    ) -> Result<Export> {
        Export::prepare_selection(state_dir, id, self, max_bytes, cancel, progress)
    }
}

#[cfg(test)]
mod tests;
