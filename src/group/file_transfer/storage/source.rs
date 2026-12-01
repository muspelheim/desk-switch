//! Metadata-only capture of selected local files and their pinned identities.
use super::{
    confined::{absolute_directory, no_links, source_absolute_directory, source_directory},
    integrity::cancelled,
};
use crate::group::file_transfer::protocol::{
    self, Description, Descriptor, DescriptorKind, Entry, Kind, MAX_ENTRIES, MAX_MANIFEST,
    MAX_TOTAL,
};
use anyhow::{Context, Result, ensure};
use cap_fs_ext::DirExt;
use cap_std::{
    fs::{Dir, Metadata},
    time::SystemTime,
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    path::PathBuf,
    sync::atomic::AtomicBool,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct FileIdentity {
    pub(super) device: u64,
    pub(super) inode: u64,
}

impl FileIdentity {
    pub(super) fn of(metadata: &Metadata) -> Result<Self> {
        use cap_fs_ext::MetadataExt;
        no_links(metadata)?;
        // cap-std's Windows no-follow stat uses access_mode(0), which supplies
        // handle identities without requesting FILE_READ_DATA. The extension
        // returns those handle-derived IDs on Windows and dev/inode on Unix.
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SourceMetadata {
    pub(super) identity: FileIdentity,
    pub(super) directory: bool,
    pub(super) length: u64,
    pub(super) modified: Option<SystemTime>,
    pub(super) created: Option<SystemTime>,
    #[cfg(unix)]
    pub(super) changed: (i64, i64),
}

impl SourceMetadata {
    pub(crate) fn of(metadata: &Metadata) -> Result<Self> {
        no_links(metadata)?;
        ensure!(
            metadata.is_dir() || metadata.is_file(),
            "Only regular files and folders can be transferred"
        );
        Ok(Self {
            identity: FileIdentity::of(metadata)?,
            directory: metadata.is_dir(),
            length: metadata.len(),
            modified: metadata.modified().ok(),
            created: metadata.created().ok(),
            #[cfg(unix)]
            changed: {
                use cap_std::fs::MetadataExt;
                (metadata.ctime(), metadata.ctime_nsec())
            },
        })
    }

    pub(crate) fn check(&self, metadata: &Metadata) -> Result<()> {
        ensure!(
            self == &Self::of(metadata)?,
            "A copied file or folder changed; copy the selection again"
        );
        Ok(())
    }
}

pub(super) struct SourceEntry {
    pub(super) name: OsString,
    pub(super) path: Vec<String>,
    pub(super) metadata: SourceMetadata,
    pub(super) children: Vec<SourceEntry>,
}

pub(super) struct SourceRoot {
    parent: Dir,
    pub(super) parent_path: PathBuf,
    pub(super) parent_identity: FileIdentity,
    pub(super) entry: SourceEntry,
}

impl SourceRoot {
    pub(super) fn check_binding(&self) -> Result<()> {
        let current_parent = source_absolute_directory(&self.parent_path)?;
        ensure!(
            FileIdentity::of(&current_parent.dir_metadata()?)? == self.parent_identity
                && FileIdentity::of(&self.parent.dir_metadata()?)? == self.parent_identity,
            "The copied source folder moved or was replaced; copy the selection again"
        );
        self.entry
            .metadata
            .check(&self.parent.symlink_metadata(&self.entry.name)?)?;
        if self.entry.metadata.directory {
            // Reopen for this check instead of retaining a child directory
            // handle. On Windows a live child handle can block renaming the
            // selected folder's parent while a clipboard offer waits.
            let directory = source_directory(&self.parent, &self.entry.name)?;
            self.entry.metadata.check(&directory.dir_metadata()?)?;
        }
        Ok(())
    }

    pub(super) fn pin_for_read(&self) -> Result<(Dir, Option<Dir>)> {
        self.check_binding()?;
        // cap-std intentionally prevents Windows directory replacement while
        // its confined operations resolve relative names. Upgrade capture's
        // share-delete metadata pins for the bounded, demanded snapshot only.
        let parent = absolute_directory(&self.parent_path, false)?;
        ensure!(
            FileIdentity::of(&parent.dir_metadata()?)? == self.parent_identity,
            "The copied source folder moved or was replaced; copy the selection again"
        );
        self.entry
            .metadata
            .check(&parent.symlink_metadata(&self.entry.name)?)?;
        let directory = if self.entry.metadata.directory {
            let directory = parent.open_dir_nofollow(&self.entry.name)?;
            self.entry.metadata.check(&directory.dir_metadata()?)?;
            Some(directory)
        } else {
            None
        };
        Ok((parent, directory))
    }
}

/// An in-memory selection containing display metadata and directory capabilities
/// only. Capturing it never opens source files for content, hashes them, creates
/// transfer storage, or retains an ambient path as authority to read later.
pub struct SourceSelection {
    pub description: Description,
    pub(super) captured_description: Description,
    pub(super) roots: Vec<SourceRoot>,
}

impl SourceSelection {
    pub fn capture(paths: &[PathBuf], cancel: &AtomicBool) -> Result<Self> {
        cancelled(cancel)?;
        ensure!(
            !paths.is_empty() && paths.len() <= MAX_ENTRIES,
            "Choose files or folders to send"
        );
        let mut description = Description {
            name: String::new(),
            roots: Vec::new(),
            entries: Vec::new(),
            total: 0,
        };
        let mut roots = Vec::new();
        let mut used = BTreeSet::new();
        // Reserve the envelope and display name, and account for the later
        // manifest's checksums now so paste cannot exceed the metadata limit.
        let mut metadata_bytes = 1024_usize;
        for source in paths {
            cancelled(cancel)?;
            let name = source
                .file_name()
                .and_then(OsStr::to_str)
                .context("File names must be valid Unicode")?;
            protocol::valid_component(name)?;
            let mut candidate = name.to_owned();
            let mut unique = false;
            for suffix in 2..=MAX_ENTRIES + 1 {
                if used.insert(candidate.to_lowercase()) {
                    unique = true;
                    break;
                }
                candidate = format!("{name} ({suffix})");
                protocol::valid_component(&candidate)?;
            }
            ensure!(unique, "File names collide");
            metadata_bytes += serde_json::to_vec(&candidate)?.len() + 1;
            ensure!(
                metadata_bytes <= MAX_MANIFEST,
                "Transfer metadata is too large"
            );
            let parent_path = source
                .parent()
                .context("Choose a file or folder")?
                .to_owned();
            let parent = source_absolute_directory(&parent_path)?;
            let parent_identity = FileIdentity::of(&parent.dir_metadata()?)?;
            let metadata = SourceMetadata::of(&parent.symlink_metadata(name)?)?;
            let directory = if metadata.directory {
                let directory = source_directory(&parent, OsStr::new(name))?;
                metadata.check(&directory.dir_metadata()?)?;
                Some(directory)
            } else {
                None
            };
            let entry = capture_source_entry(
                &parent,
                OsStr::new(name),
                vec![candidate.clone()],
                directory.as_ref(),
                &mut description,
                &mut metadata_bytes,
                cancel,
            )?;
            let root = SourceRoot {
                parent,
                parent_path,
                parent_identity,
                entry,
            };
            root.check_binding()?;
            roots.push(root);
            description.roots.push(candidate);
        }
        description.name = if description.roots.len() == 1 {
            description.roots[0].clone()
        } else {
            format!("{} items", description.roots.len())
        };
        description.validate()?;
        cancelled(cancel)?;
        Ok(Self {
            captured_description: description.clone(),
            description,
            roots,
        })
    }
}

fn capture_source_entry(
    parent: &Dir,
    name: &OsStr,
    path: Vec<String>,
    pinned: Option<&Dir>,
    description: &mut Description,
    metadata_bytes: &mut usize,
    cancel: &AtomicBool,
) -> Result<SourceEntry> {
    cancelled(cancel)?;
    ensure!(
        path.len() <= 64 && description.entries.len() < MAX_ENTRIES,
        "The transfer contains too many files or nested folders"
    );
    ensure!(
        path.iter().map(String::len).sum::<usize>() + path.len() <= 4096,
        "The file transfer path is too deep or too long"
    );
    let metadata = SourceMetadata::of(&parent.symlink_metadata(name)?)?;
    let kind = if metadata.directory {
        DescriptorKind::Directory
    } else {
        description.total = description
            .total
            .checked_add(metadata.length)
            .filter(|total| *total <= MAX_TOTAL)
            .context("The copied files exceed their sharing limits")?;
        DescriptorKind::File {
            size: metadata.length,
        }
    };
    charge_entry(
        &Entry {
            path: path.clone(),
            kind: match kind {
                DescriptorKind::Directory => Kind::Directory,
                DescriptorKind::File { size } => Kind::File {
                    size,
                    sha256: "0".repeat(64),
                },
            },
        },
        metadata_bytes,
    )?;
    description.entries.push(Descriptor {
        path: path.clone(),
        kind,
    });
    let mut children = Vec::new();
    if metadata.directory {
        let directory = match pinned {
            Some(directory) => directory.try_clone()?,
            None => source_directory(parent, name)?,
        };
        metadata.check(&directory.dir_metadata()?)?;
        // Retain only the bounded captured tree. Do not collect an unbounded
        // sibling list, sort it, or open any child file to enumerate metadata.
        for entry in directory.entries()? {
            cancelled(cancel)?;
            let name = entry?.file_name();
            let text = name.to_str().context("File names must be valid Unicode")?;
            protocol::valid_component(text)?;
            let mut next = path.clone();
            next.push(text.to_owned());
            children.push(capture_source_entry(
                &directory,
                &name,
                next,
                None,
                description,
                metadata_bytes,
                cancel,
            )?);
        }
        metadata.check(&directory.dir_metadata()?)?;
    }
    metadata.check(&parent.symlink_metadata(name)?)?;
    Ok(SourceEntry {
        name: name.to_owned(),
        path,
        metadata,
        children,
    })
}

pub(super) fn check_source_children(
    directory: &Dir,
    children: &[SourceEntry],
    cancel: &AtomicBool,
) -> Result<()> {
    let mut names = children
        .iter()
        .map(|child| child.name.clone())
        .collect::<BTreeSet<_>>();
    for entry in directory.entries()? {
        cancelled(cancel)?;
        ensure!(
            names.remove(&entry?.file_name()),
            "A copied folder changed; copy the selection again"
        );
    }
    ensure!(
        names.is_empty(),
        "A copied folder changed; copy the selection again"
    );
    Ok(())
}

pub(super) fn check_source_entry(
    parent: &Dir,
    entry: &SourceEntry,
    pinned: Option<&Dir>,
    cancel: &AtomicBool,
) -> Result<()> {
    cancelled(cancel)?;
    entry
        .metadata
        .check(&parent.symlink_metadata(&entry.name)?)?;
    if entry.metadata.directory {
        let directory = match pinned {
            Some(directory) => directory.try_clone()?,
            None => parent.open_dir_nofollow(&entry.name)?,
        };
        entry.metadata.check(&directory.dir_metadata()?)?;
        check_source_children(&directory, &entry.children, cancel)?;
        for child in &entry.children {
            check_source_entry(&directory, child, None, cancel)?;
        }
        entry.metadata.check(&directory.dir_metadata()?)?;
    }
    entry
        .metadata
        .check(&parent.symlink_metadata(&entry.name)?)?;
    Ok(())
}

pub(super) fn charge_entry(entry: &Entry, bytes: &mut usize) -> Result<()> {
    *bytes = bytes
        .checked_add(serde_json::to_vec(entry)?.len() + 1)
        .context("Transfer metadata is too large")?;
    ensure!(*bytes <= MAX_MANIFEST, "Transfer metadata is too large");
    Ok(())
}

#[cfg(test)]
mod tests;
