//! Immutable Move intent and durable, per-root progress receipts.
use super::{
    JOURNAL_LIMIT, MOVE_FORMAT, SourceMoveBinding,
    captured::{
        CapturedEntry, Identity, captured_root_digest, identity_tuple, manifest_kinds,
        validate_entry,
    },
};
use crate::group::file_transfer::{
    protocol::{self, Manifest},
    source_trash::{self, TrashPlan, TrashReceipt},
    storage::{
        TEMP,
        confined::{
            absolute_directory, directory, exists, missing, open_file, private_builder,
            private_directory, read_json, sync_dir, write_new,
        },
    },
};
use anyhow::{Context, Result, bail, ensure};
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};

const OWNER_LIMIT: usize = 4096;
const ROOT_CHECKPOINT_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(super) enum RootPhase {
    Untouched,
    Intent,
    Retained,
    TrashIntent,
    TrashCommitted,
    Restored,
    NeedsRecovery,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RootRecord {
    pub(super) parent: PathBuf,
    pub(super) parent_identity: Identity,
    pub(super) entry: CapturedEntry,
    pub(super) quarantine: String,
    pub(super) quarantine_identity: Option<Identity>,
    pub(super) trash_plan: Option<TrashPlan>,
    pub(super) trash_receipt: Option<TrashReceipt>,
    pub(super) phase: RootPhase,
    pub(super) detail: String,
}

impl RootRecord {
    pub(super) fn original(&self) -> PathBuf {
        self.parent.join(&self.entry.name)
    }

    pub(super) fn recovery(&self) -> PathBuf {
        self.parent.join(&self.quarantine)
    }

    pub(super) fn pin_parent(&self) -> Result<Dir> {
        let directory = absolute_directory(&self.parent, false)?;
        ensure!(
            Identity::of(&directory.dir_metadata()?)? == self.parent_identity,
            "The original source parent moved or was replaced; recovery requires attention"
        );
        Ok(directory)
    }

    pub(super) fn pin_quarantine(&self, parent: &Dir, binding: &SourceMoveBinding) -> Result<Dir> {
        let quarantine = directory(parent, OsStr::new(&self.quarantine), false)?;
        private_directory(&quarantine)?;
        source_trash::require_private_dir(&quarantine)?;
        let identity = Identity::of(&quarantine.dir_metadata()?)?;
        ensure!(
            self.quarantine_identity.as_ref() == Some(&identity),
            "The source recovery directory identity changed"
        );
        let owner: QuarantineOwner = read_json(&quarantine, "owner.json", OWNER_LIMIT)?;
        ensure!(
            owner == QuarantineOwner::new(binding, self, identity),
            "The recovery directory does not belong to this Cut"
        );
        Ok(quarantine)
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Journal {
    pub(super) format: u16,
    pub(super) binding: SourceMoveBinding,
    pub(super) manifest: Manifest,
    pub(super) roots: Vec<RootRecord>,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
struct CheckpointOwner {
    format: u16,
    binding: SourceMoveBinding,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RootCheckpoint {
    format: u16,
    binding: SourceMoveBinding,
    index: usize,
    parent_identity: Identity,
    source_identity: Identity,
    quarantine_identity: Option<Identity>,
    phase: RootPhase,
    trash_plan: Option<TrashPlan>,
    trash_receipt: Option<TrashReceipt>,
    detail: String,
}

#[derive(Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct QuarantineOwner {
    format: u16,
    binding: SourceMoveBinding,
    parent: Identity,
    source: Identity,
    quarantine: Identity,
}

impl QuarantineOwner {
    pub(super) fn new(
        binding: &SourceMoveBinding,
        root: &RootRecord,
        quarantine: Identity,
    ) -> Self {
        Self {
            format: MOVE_FORMAT,
            binding: binding.clone(),
            parent: root.parent_identity.clone(),
            source: root.entry.metadata.identity.clone(),
            quarantine,
        }
    }
}

pub(super) fn quarantine_name(binding: &SourceMoveBinding, index: usize) -> String {
    format!(".desk-switch-move-{}-{index:08x}", binding.cut_grant)
}

pub(super) fn journal_directory(state_dir: &Path, create: bool) -> Result<Option<Dir>> {
    let mut current = match absolute_directory(state_dir, create) {
        Ok(directory) => directory,
        Err(error) if !create && missing(&error) => return Ok(None),
        Err(error) => return Err(error),
    };
    for name in ["file-transfer", "source-moves"] {
        let created = if create && name == "source-moves" {
            match current.create_dir_with(name, &private_builder()) {
                Ok(()) => {
                    sync_dir(&current)?;
                    true
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
                Err(error) => return Err(error.into()),
            }
        } else {
            false
        };
        current = match directory(&current, OsStr::new(name), create && name != "source-moves") {
            Ok(directory) => directory,
            Err(error) if !create && missing(&error) => return Ok(None),
            Err(error) => return Err(error),
        };
        if created {
            source_trash::protect_new_private_dir(&current)?;
        }
        private_directory(&current)?;
        if name == "source-moves" {
            source_trash::require_private_dir(&current)?;
        }
    }
    Ok(Some(current))
}

pub(super) fn journal_bytes(journal: &Journal) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(journal)?;
    ensure!(
        bytes.len() <= JOURNAL_LIMIT,
        "Source Move recovery metadata exceeds its limits"
    );
    Ok(bytes)
}

fn checkpoint_directory_name(name: &str) -> Result<String> {
    let prefix = name
        .strip_suffix(".json")
        .context("Invalid source Move journal name")?;
    ensure!(
        protocol::valid_hash(prefix),
        "Invalid source Move journal identity"
    );
    Ok(format!("{prefix}-roots"))
}

pub(super) fn create_checkpoints(
    parent: &Dir,
    name: &str,
    binding: &SourceMoveBinding,
) -> Result<()> {
    let name = checkpoint_directory_name(name)?;
    // An orphan from an interrupted initial receipt is not reused. No source
    // can have moved before its immutable batch receipt was committed.
    parent.create_dir_with(&name, &private_builder())?;
    let checkpoints = directory(parent, OsStr::new(&name), false)?;
    source_trash::protect_new_private_dir(&checkpoints)?;
    private_directory(&checkpoints)?;
    source_trash::require_private_dir(&checkpoints)?;
    write_new(
        &checkpoints,
        "owner.json",
        &serde_json::to_vec(&CheckpointOwner {
            format: MOVE_FORMAT,
            binding: binding.clone(),
        })?,
    )?;
    sync_dir(parent)
}

fn open_checkpoints(parent: &Dir, name: &str, binding: &SourceMoveBinding) -> Result<Dir> {
    let name = checkpoint_directory_name(name)?;
    let checkpoints = directory(parent, OsStr::new(&name), false)?;
    private_directory(&checkpoints)?;
    source_trash::require_private_dir(&checkpoints)?;
    ensure!(
        read_json::<CheckpointOwner>(&checkpoints, "owner.json", OWNER_LIMIT)?
            == CheckpointOwner {
                format: MOVE_FORMAT,
                binding: binding.clone()
            },
        "The source Move checkpoints belong to a different Cut"
    );
    Ok(checkpoints)
}

pub(super) fn checkpoint_bytes(journal: &Journal, index: usize) -> Result<Vec<u8>> {
    let root = journal
        .roots
        .get(index)
        .context("Unknown source Move root checkpoint")?;
    let checkpoint = RootCheckpoint {
        format: MOVE_FORMAT,
        binding: journal.binding.clone(),
        index,
        parent_identity: root.parent_identity.clone(),
        source_identity: root.entry.metadata.identity.clone(),
        quarantine_identity: root.quarantine_identity.clone(),
        phase: root.phase,
        trash_plan: root.trash_plan.clone(),
        trash_receipt: root.trash_receipt.clone(),
        detail: root.detail.clone(),
    };
    let bytes = serde_json::to_vec(&checkpoint)?;
    ensure!(
        bytes.len() <= ROOT_CHECKPOINT_LIMIT,
        "The source Move root checkpoint exceeds its limits"
    );
    Ok(bytes)
}

pub(super) fn persist_root(
    parent: &Dir,
    name: &str,
    journal: &Journal,
    index: usize,
) -> Result<()> {
    let checkpoints = open_checkpoints(parent, name, &journal.binding)?;
    let bytes = checkpoint_bytes(journal, index)?;
    write_atomic(&checkpoints, &format!("r{index:08x}.json"), &bytes)
}

pub(super) fn write_atomic(parent: &Dir, name: &str, bytes: &[u8]) -> Result<()> {
    for _ in 0..128 {
        let temporary = format!(
            ".move-journal-{:x}-{:x}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        );
        let mut file = match open_file(parent, &temporary, true, true) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                continue;
            }
            Err(error) => return Err(error),
        };
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            drop(file);
            // Only this fixed private root checkpoint is replaced. The batch
            // manifest is immutable. Source renames use native NOREPLACE.
            parent.rename(&temporary, parent, name)?;
            sync_dir(parent)
        })();
        if result.is_err() {
            let _ = parent.remove_file(&temporary);
        }
        return result;
    }
    bail!("Could not save source Move recovery metadata")
}

pub(super) fn load_journal(
    parent: &Dir,
    name: &str,
    binding: &SourceMoveBinding,
) -> Result<Journal> {
    let mut journal: Journal = read_json(parent, name, JOURNAL_LIMIT)?;
    validate_journal(&journal, binding)?;
    ensure!(
        journal
            .roots
            .iter()
            .all(|root| root.phase == RootPhase::Untouched
                && root.quarantine_identity.is_none()
                && root.trash_plan.is_none()
                && root.trash_receipt.is_none()),
        "The immutable source Move batch contains unexpected mutable state"
    );
    let checkpoints = open_checkpoints(parent, name, binding)?;
    for (index, root) in journal.roots.iter_mut().enumerate() {
        let name = format!("r{index:08x}.json");
        if !exists(&checkpoints, &name)? {
            continue;
        }
        let saved: RootCheckpoint = read_json(&checkpoints, &name, ROOT_CHECKPOINT_LIMIT)?;
        ensure!(
            saved.format == MOVE_FORMAT
                && saved.binding == *binding
                && saved.index == index
                && saved.parent_identity == root.parent_identity
                && saved.source_identity == root.entry.metadata.identity,
            "A source Move root checkpoint belongs to another source"
        );
        root.quarantine_identity = saved.quarantine_identity;
        root.phase = saved.phase;
        root.trash_plan = saved.trash_plan;
        root.trash_receipt = saved.trash_receipt;
        root.detail = saved.detail;
    }
    validate_journal(&journal, binding)?;
    Ok(journal)
}

pub(super) fn validate_journal(journal: &Journal, binding: &SourceMoveBinding) -> Result<()> {
    binding.validate()?;
    journal.manifest.validate()?;
    ensure!(
        journal.format == MOVE_FORMAT
            && journal.binding == *binding
            && journal.manifest.id == binding.export
            && journal.manifest.digest()? == binding.manifest_digest
            && journal.roots.len() == journal.manifest.roots.len()
            && !journal.roots.is_empty(),
        "The source Move journal belongs to a different Cut or paste"
    );
    let kinds = manifest_kinds(&journal.manifest);
    let roots = journal
        .roots
        .iter()
        .map(|root| (&root.parent, &root.parent_identity, &root.entry))
        .collect::<Vec<_>>();
    ensure!(
        captured_root_digest(&roots)? == binding.cut_roots,
        "The saved source Move identities or paths changed"
    );
    let mut paths = BTreeSet::new();
    for (index, root) in journal.roots.iter().enumerate() {
        ensure!(
            root.parent.is_absolute()
                && root.quarantine == quarantine_name(binding, index)
                && root.entry.path == [journal.manifest.roots[index].clone()],
            "The saved source Move root is invalid"
        );
        protocol::valid_component(&root.entry.name)?;
        if let Some(plan) = &root.trash_plan {
            ensure!(
                plan.original == root.original()
                    && plan.source_identity == identity_tuple(&root.entry.metadata.identity)
                    && Some(plan.quarantine_identity)
                        == root.quarantine_identity.as_ref().map(identity_tuple)
                    && plan.token == trash_token(binding, index),
                "The saved Trash plan belongs to a different source"
            );
        }
        if let Some(receipt) = &root.trash_receipt {
            ensure!(
                root.trash_plan.as_ref() == Some(&receipt.plan)
                    && receipt.item_identity == identity_tuple(&root.entry.metadata.identity)
                    && receipt.item.is_absolute(),
                "The saved Trash receipt belongs to a different source"
            );
        }
        ensure!(
            !matches!(
                root.phase,
                RootPhase::TrashIntent | RootPhase::TrashCommitted
            ) || root.trash_plan.is_some(),
            "The saved source Move is missing its Trash plan"
        );
        ensure!(
            root.phase != RootPhase::TrashCommitted || root.trash_receipt.is_some(),
            "The saved source Move is missing its Trash receipt"
        );
        validate_entry(&root.entry, &kinds, &mut paths)?;
    }
    ensure!(
        paths.len() == kinds.len(),
        "The saved source Move tree is incomplete"
    );
    Ok(())
}

pub(super) fn trash_token(binding: &SourceMoveBinding, index: usize) -> String {
    let mut hash = Sha256::new();
    hash.update(b"Desk Switch source Move Trash handoff\0");
    hash.update(binding.cut_grant.as_bytes());
    hash.update(binding.offer.as_bytes());
    hash.update((index as u64).to_le_bytes());
    format!("{:x}", hash.finalize())[..32].to_owned()
}
