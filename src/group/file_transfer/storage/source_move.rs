//! Single-use source-side cut finalization after a complete native Move receipt.
//!
//! This module never permanently deletes a selected source. It atomically
//! detaches verified originals into an exclusively owned recovery directory on
//! the same volume, then hands them to recoverable platform Trash. Retention is
//! reported as needing recovery, not as a finished Move. A journal grants no
//! authority to detach an original after a restart.

mod captured;
mod detach;
mod journal;
mod recovery;
mod rename;
#[cfg(all(test, any(windows, target_os = "linux")))]
mod tests;

use super::{
    confined::{exists, write_new},
    source::SourceSelection,
};
use crate::group::file_transfer::protocol::{self, MAX_MANIFEST, Manifest};
use captured::{CapturedEntry, Identity, captured_root_digest, manifest_kinds, verify_entry};
use detach::{detach_root, handoff_to_trash};
use journal::{
    Journal, RootPhase, RootRecord, create_checkpoints, journal_bytes, journal_directory,
    load_journal, persist_root, quarantine_name, validate_journal,
};
use recovery::{outcome_from_live, reconcile};

pub use recovery::{NoSourceMoveJournal, recover_source_move};
pub(crate) use rename::move_no_replace;
#[cfg(any(target_os = "linux", all(test, windows)))]
pub(crate) use rename::rename_for_trash;

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Mutex,
};

const MOVE_FORMAT: u16 = 1;
const JOURNAL_LIMIT: usize = 16 * 1024 * 1024;
const MAX_JOURNALS: usize = 1024;
static FINALIZING: Mutex<()> = Mutex::new(());

/// The service constructs this only after matching a local, explicit Cut grant
/// and a successful, verified, full-batch native destination Move receipt.
/// None of these fields is a source path or grants source filesystem authority.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourceMoveBinding {
    pub workspace: String,
    pub peer: String,
    pub offer: String,
    pub paste: String,
    pub export: String,
    pub manifest_digest: String,
    pub cut_grant: String,
    pub cut_roots: String,
}

impl SourceMoveBinding {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.workspace.is_empty()
                && self.workspace.len() <= 256
                && !self.workspace.chars().any(char::is_control),
            "Invalid source Move workspace"
        );
        crate::group::model::valid_key(&self.peer)?;
        for id in [&self.offer, &self.paste, &self.export, &self.cut_grant] {
            protocol::valid_id(id)?;
        }
        ensure!(
            protocol::valid_hash(&self.manifest_digest) && protocol::valid_hash(&self.cut_roots),
            "Invalid source Move content binding"
        );
        Ok(())
    }

    fn journal_name(&self) -> Result<String> {
        self.validate()?;
        let mut hash = Sha256::new();
        hash.update(b"Desk Switch single-use source Cut\0");
        // A new paste, export or peer must not grant a second detachment of the
        // same local Cut. The first journal fixes those additional bindings.
        for value in [&self.workspace, &self.offer, &self.cut_grant] {
            hash.update((value.len() as u64).to_le_bytes());
            hash.update(value.as_bytes());
        }
        Ok(format!("{:x}.json", hash.finalize()))
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum SourceMoveState {
    /// Every original has a verified platform Trash/Recycle Bin receipt. A
    /// retained recovery payload must never be presented as this state.
    Moved,
    OriginalsRetained,
    NeedsRecovery,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct RecoveryLocation {
    pub original: PathBuf,
    pub recovery: Option<PathBuf>,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SourceMoveOutcome {
    pub state: SourceMoveState,
    pub locations: Vec<RecoveryLocation>,
}

impl SourceSelection {
    /// Metadata-only binding to the locally captured Cut roots. Calling this
    /// does not create transfer storage, read contents, or grant Move authority.
    pub fn cut_root_digest(&self) -> Result<String> {
        ensure!(
            self.description == self.captured_description,
            "The copied file description changed"
        );
        let mut roots = Vec::new();
        let mut identities = BTreeSet::new();
        let mut metadata_bytes = 0usize;
        for root in &self.roots {
            let entry = CapturedEntry::from_source(&root.entry)?;
            ensure!(
                identities.insert(entry.metadata.identity.clone()),
                "A source was selected more than once; cut each source once"
            );
            metadata_bytes = metadata_bytes
                .checked_add(root.parent_path.as_os_str().len())
                .context("The Cut metadata exceeds its limits")?;
            ensure!(
                metadata_bytes <= MAX_MANIFEST,
                "The Cut source paths exceed their limits"
            );
            roots.push((
                root.parent_path.clone(),
                Identity::from(&root.parent_identity),
                entry,
            ));
        }
        for (_, _, entry) in &roots {
            entry.add_identities(&identities, false)?;
        }
        captured_root_digest(&roots)
    }

    /// Consume the local selection once the service has authenticated a complete
    /// native Move receipt for this exact Cut, paste, export and verified bytes.
    /// A cache download, EOF, close/release, or Copy result must never call this.
    #[cfg(test)]
    // The progress-free wrapper is only used by the Windows and Linux
    // source-cleanup tests, so the macOS test build never calls it.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    pub fn finalize_move(
        self,
        state_dir: &Path,
        manifest: &Manifest,
        binding: &SourceMoveBinding,
    ) -> Result<SourceMoveOutcome> {
        self.finalize_move_with_progress(state_dir, manifest, binding, |_, _, _| {})
    }

    /// Publish brief source-cleanup progress from the bounded worker. The
    /// callback must not reenter storage or perform GUI work synchronously.
    pub fn finalize_move_with_progress(
        self,
        state_dir: &Path,
        manifest: &Manifest,
        binding: &SourceMoveBinding,
        mut progress: impl FnMut(usize, usize, &str),
    ) -> Result<SourceMoveOutcome> {
        binding.validate()?;
        manifest.validate()?;
        ensure!(
            binding.export == manifest.id
                && binding.manifest_digest == manifest.digest()?
                && manifest.description() == self.captured_description
                && binding.cut_roots == self.cut_root_digest()?,
            "The native Move receipt does not match the locally cut originals"
        );
        let _guard = FINALIZING
            .lock()
            .map_err(|_| anyhow::anyhow!("Source Move recovery is unavailable"))?;
        let journals =
            journal_directory(state_dir, true)?.context("Source Move recovery is unavailable")?;
        let name = binding.journal_name()?;
        if exists(&journals, &name)? {
            // Existing intent is terminal source authority. Never attempt an
            // original rename again, even if a crash left no recovery payload.
            let saved = load_journal(&journals, &name, binding)?;
            progress(saved.roots.len(), saved.roots.len(), "");
            return reconcile(&saved);
        }
        let mut count = 0usize;
        for entry in journals.entries()? {
            let _ = entry?;
            count += 1;
            ensure!(
                count < MAX_JOURNALS * 2,
                "Source Move recovery history is full; originals were retained"
            );
        }
        let mut journal = Journal {
            format: MOVE_FORMAT,
            binding: binding.clone(),
            manifest: manifest.clone(),
            roots: self
                .roots
                .iter()
                .enumerate()
                .map(|(index, root)| {
                    Ok(RootRecord {
                        parent: root.parent_path.clone(),
                        parent_identity: Identity::from(&root.parent_identity),
                        entry: CapturedEntry::from_source(&root.entry)?,
                        quarantine: quarantine_name(binding, index),
                        quarantine_identity: None,
                        trash_plan: None,
                        trash_receipt: None,
                        phase: RootPhase::Untouched,
                        detail: "The original source was retained".into(),
                    })
                })
                .collect::<Result<_>>()?,
        };
        validate_journal(&journal, binding)?;
        let bytes = journal_bytes(&journal)?;
        // New-only receipt persistence serializes competing application
        // processes too. No source namespace has changed at this point.
        create_checkpoints(&journals, &name, binding)?;
        write_new(&journals, &name, &bytes)?;
        let kinds = manifest_kinds(manifest);

        // Verify the entire batch before detaching any root. The service has
        // already required a successful native full-batch destination receipt.
        for index in 0..journal.roots.len() {
            progress(0, journal.roots.len(), &journal.roots[index].entry.name);
            let result = (|| {
                self.roots[index].check_binding()?;
                let parent = journal.roots[index].pin_parent()?;
                verify_entry(
                    &parent,
                    OsStr::new(&journal.roots[index].entry.name),
                    &journal.roots[index].entry,
                    &kinds,
                    false,
                )
            })();
            if let Err(error) = result {
                journal.roots[index].detail = format!("The original was retained: {error:#}");
                persist_root(&journals, &name, &journal, index)?;
                return Ok(outcome_from_live(&journal));
            }
        }
        // Captured roots keep only their parent capability; the selected child
        // is reopened for each bound read. Open the identity-checked native
        // rename handle without a lingering child directory handle.
        for index in 0..journal.roots.len() {
            let result = detach_root(&journals, &name, &mut journal, index, &kinds);
            if let Err(error) = result {
                let root = &mut journal.roots[index];
                if root.phase == RootPhase::Intent || root.phase == RootPhase::Retained {
                    root.phase = RootPhase::NeedsRecovery;
                }
                root.detail = if root.phase == RootPhase::Untouched {
                    format!("The original was retained: {error:#}")
                } else {
                    format!("Source recovery requires attention: {error:#}")
                };
                // Intent was durably saved before rename. Failure to save this
                // additional explanation cannot cause replay on the next run.
                let _ = persist_root(&journals, &name, &journal, index);
                progress(
                    index + 1,
                    journal.roots.len(),
                    &journal.roots[index].entry.name,
                );
                break;
            }
            if journal.roots[index].phase == RootPhase::Retained
                && let Err(error) = handoff_to_trash(&journals, &name, &mut journal, index)
            {
                let root = &mut journal.roots[index];
                if matches!(
                    root.phase,
                    RootPhase::TrashIntent | RootPhase::TrashCommitted
                ) {
                    root.phase = RootPhase::NeedsRecovery;
                }
                root.detail = format!(
                    "The source is retained for recovery; Trash did not produce a durable completion receipt: {error:#}"
                );
                let _ = persist_root(&journals, &name, &journal, index);
            }
            progress(
                index + 1,
                journal.roots.len(),
                &journal.roots[index].entry.name,
            );
        }
        Ok(outcome_from_live(&journal))
    }
}
