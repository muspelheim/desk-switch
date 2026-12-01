//! Serialized Cut identities and verification against the immutable manifest.
use super::JOURNAL_LIMIT;
use crate::group::file_transfer::{
    protocol::{self, MAX_ENTRIES, Manifest},
    storage::{
        confined::{open_file, regular},
        integrity::{NO_CANCEL, finished_hash, hash_prefix},
        source::{FileIdentity, SourceEntry, SourceMetadata},
    },
};
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::DirExt;
use cap_std::fs::{Dir, Metadata};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsStr,
    io::Read,
    time::SystemTime,
};

#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    pub(super) device: u64,
    pub(super) inode: u64,
}

impl Identity {
    pub(super) fn of(metadata: &Metadata) -> Result<Self> {
        Ok(Self::from(&FileIdentity::of(metadata)?))
    }
}

impl From<&FileIdentity> for Identity {
    fn from(value: &FileIdentity) -> Self {
        Self {
            device: value.device,
            inode: value.inode,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CapturedMetadata {
    pub(super) identity: Identity,
    directory: bool,
    length: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
}

impl CapturedMetadata {
    fn from_source(metadata: &SourceMetadata) -> Self {
        Self {
            identity: Identity::from(&metadata.identity),
            directory: metadata.directory,
            length: metadata.length,
            modified: metadata.modified.map(|time| time.into_std()),
            created: metadata.created.map(|time| time.into_std()),
            #[cfg(unix)]
            changed: metadata.changed,
        }
    }

    pub(super) fn check(&self, metadata: &Metadata, renamed_root: bool) -> Result<()> {
        #[cfg(unix)]
        let mut current = Self::from_source(&SourceMetadata::of(metadata)?);
        #[cfg(not(unix))]
        let current = Self::from_source(&SourceMetadata::of(metadata)?);
        // Renaming the selected root changes its Unix ctime. Descendant
        // identities, metadata, names and file hashes still match exactly.
        #[cfg(unix)]
        if renamed_root {
            current.changed = self.changed;
        }
        #[cfg(not(unix))]
        let _ = renamed_root;
        ensure!(
            self == &current,
            "An original file or folder changed after it was cut"
        );
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct CapturedEntry {
    pub(super) name: String,
    pub(super) path: Vec<String>,
    pub(super) metadata: CapturedMetadata,
    pub(super) children: Vec<CapturedEntry>,
}

#[derive(Serialize)]
struct FlatEntryRef<'a> {
    name: &'a str,
    path: &'a [String],
    metadata: &'a CapturedMetadata,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FlatEntry {
    name: String,
    path: Vec<String>,
    metadata: CapturedMetadata,
}

// A flat durable representation keeps a valid 64-level selection below JSON's
// parser nesting limit. Recovery never needs to disable that safety bound.
impl Serialize for CapturedEntry {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        fn flatten<'a>(entry: &'a CapturedEntry, entries: &mut Vec<FlatEntryRef<'a>>) {
            entries.push(FlatEntryRef {
                name: &entry.name,
                path: &entry.path,
                metadata: &entry.metadata,
            });
            for child in &entry.children {
                flatten(child, entries);
            }
        }
        let mut entries = Vec::new();
        flatten(self, &mut entries);
        entries.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for CapturedEntry {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        use serde::de::Error;
        fn build<E: Error>(
            entry: FlatEntry,
            children: &mut BTreeMap<Vec<String>, Vec<FlatEntry>>,
        ) -> std::result::Result<CapturedEntry, E> {
            let descendants = children
                .remove(&entry.path)
                .unwrap_or_default()
                .into_iter()
                .map(|child| build::<E>(child, children))
                .collect::<std::result::Result<_, _>>()?;
            Ok(CapturedEntry {
                name: entry.name,
                path: entry.path,
                metadata: entry.metadata,
                children: descendants,
            })
        }
        let entries = Vec::<FlatEntry>::deserialize(deserializer)?;
        if entries.is_empty() || entries.len() > MAX_ENTRIES {
            return Err(D::Error::custom("Invalid source Move tree size"));
        }
        let mut entries = entries.into_iter();
        let root = entries.next().expect("Nonempty tree checked above");
        if root.path.len() != 1 {
            return Err(D::Error::custom("Invalid source Move root depth"));
        }
        let mut paths = BTreeSet::from([root.path.clone()]);
        let mut children = BTreeMap::<Vec<String>, Vec<FlatEntry>>::new();
        for entry in entries {
            if !(2..=64).contains(&entry.path.len()) || !paths.insert(entry.path.clone()) {
                return Err(D::Error::custom(
                    "Invalid source Move child depth or duplicate path",
                ));
            }
            children
                .entry(entry.path[..entry.path.len() - 1].to_vec())
                .or_default()
                .push(entry);
        }
        let root = build::<D::Error>(root, &mut children)?;
        if !children.is_empty() {
            return Err(D::Error::custom("A source Move child has no parent"));
        }
        Ok(root)
    }
}

impl CapturedEntry {
    pub(super) fn from_source(entry: &SourceEntry) -> Result<Self> {
        Ok(Self {
            name: entry
                .name
                .to_str()
                .context("File names must be valid Unicode")?
                .into(),
            path: entry.path.clone(),
            metadata: CapturedMetadata::from_source(&entry.metadata),
            children: entry
                .children
                .iter()
                .map(Self::from_source)
                .collect::<Result<_>>()?,
        })
    }

    pub(super) fn add_identities(&self, roots: &BTreeSet<Identity>, child: bool) -> Result<()> {
        ensure!(
            !child || !roots.contains(&self.metadata.identity),
            "Overlapping files or folders cannot be moved; cut each source once"
        );
        for entry in &self.children {
            entry.add_identities(roots, true)?;
        }
        Ok(())
    }
}

pub(super) fn captured_root_digest(roots: &impl Serialize) -> Result<String> {
    let bytes = serde_json::to_vec(roots)?;
    ensure!(
        bytes.len() <= JOURNAL_LIMIT / 2,
        "The Cut metadata exceeds its limits"
    );
    let mut hash = Sha256::new();
    hash.update(b"Desk Switch local captured Cut roots\0");
    hash.update(bytes);
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn validate_entry(
    entry: &CapturedEntry,
    kinds: &BTreeMap<Vec<String>, protocol::Kind>,
    paths: &mut BTreeSet<Vec<String>>,
) -> Result<()> {
    protocol::valid_component(&entry.name)?;
    ensure!(
        paths.len() < MAX_ENTRIES && paths.insert(entry.path.clone()),
        "The saved source Move paths collide"
    );
    let kind = kinds
        .get(&entry.path)
        .context("The saved source Move entry is unknown")?;
    ensure!(
        match kind {
            protocol::Kind::Directory => entry.metadata.directory,
            protocol::Kind::File { size, .. } =>
                !entry.metadata.directory
                    && entry.metadata.length == *size
                    && entry.children.is_empty(),
        },
        "The saved source Move entry changed kind or length"
    );
    let mut names = BTreeSet::new();
    for child in &entry.children {
        let mut path = entry.path.clone();
        path.push(child.name.clone());
        ensure!(
            child.path == path && names.insert(child.name.clone()),
            "The saved source Move tree is invalid"
        );
        validate_entry(child, kinds, paths)?;
    }
    Ok(())
}

pub(super) fn manifest_kinds(manifest: &Manifest) -> BTreeMap<Vec<String>, protocol::Kind> {
    manifest
        .entries
        .iter()
        .map(|entry| (entry.path.clone(), entry.kind.clone()))
        .collect()
}

fn check_children(directory: &Dir, children: &[CapturedEntry]) -> Result<()> {
    let mut names = children
        .iter()
        .map(|child| child.name.as_str())
        .collect::<BTreeSet<_>>();
    for entry in directory.entries()? {
        let name = entry?.file_name();
        ensure!(
            name.to_str().is_some_and(|name| names.remove(name)),
            "The original folder contents changed after Cut"
        );
    }
    ensure!(names.is_empty(), "An original file was removed after Cut");
    Ok(())
}

pub(super) fn verify_entry(
    parent: &Dir,
    name: &OsStr,
    entry: &CapturedEntry,
    kinds: &BTreeMap<Vec<String>, protocol::Kind>,
    renamed_root: bool,
) -> Result<()> {
    entry
        .metadata
        .check(&parent.symlink_metadata(name)?, renamed_root)?;
    if entry.metadata.directory {
        let directory = parent.open_dir_nofollow(name)?;
        entry
            .metadata
            .check(&directory.dir_metadata()?, renamed_root)?;
        check_children(&directory, &entry.children)?;
        for child in &entry.children {
            verify_entry(&directory, OsStr::new(&child.name), child, kinds, false)?;
        }
        check_children(&directory, &entry.children)?;
        entry
            .metadata
            .check(&directory.dir_metadata()?, renamed_root)?;
    } else {
        let protocol::Kind::File { size, sha256 } =
            kinds.get(&entry.path).context("Unknown source Move file")?
        else {
            bail!("The original file changed kind");
        };
        let mut file = open_file(parent, name, false, false)?;
        entry
            .metadata
            .check(&regular(&file, false)?, renamed_root)?;
        ensure!(
            finished_hash(&hash_prefix(&mut file, *size, &NO_CANCEL)?) == *sha256,
            "An original file no longer matches the verified destination bytes"
        );
        let mut extra = [0u8; 1];
        ensure!(
            file.read(&mut extra)? == 0,
            "An original file grew after Cut"
        );
        entry
            .metadata
            .check(&regular(&file, false)?, renamed_root)?;
    }
    entry
        .metadata
        .check(&parent.symlink_metadata(name)?, renamed_root)
}

pub(super) fn identity_tuple(identity: &Identity) -> (u64, u64) {
    (identity.device, identity.inode)
}
