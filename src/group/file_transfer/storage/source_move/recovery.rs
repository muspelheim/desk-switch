//! Read source Move receipts and inspect retained payloads without replaying intent.
use super::{
    FINALIZING, RecoveryLocation, SourceMoveBinding, SourceMoveOutcome, SourceMoveState,
    captured::{Identity, manifest_kinds, verify_entry},
    journal::{Journal, RootPhase, journal_directory, load_journal},
};
use crate::group::file_transfer::{
    source_trash::{self, TrashReceipt, TrashStatus},
    storage::confined::exists,
};
use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

pub(super) fn outcome_from_live(journal: &Journal) -> SourceMoveOutcome {
    let mut needs_recovery = false;
    let locations = journal
        .roots
        .iter()
        .map(|root| {
            let retained = matches!(
                root.phase,
                RootPhase::Intent
                    | RootPhase::Retained
                    | RootPhase::TrashIntent
                    | RootPhase::NeedsRecovery
            );
            needs_recovery |= retained;
            RecoveryLocation {
                original: root.original(),
                recovery: root
                    .trash_receipt
                    .as_ref()
                    .map(|receipt| receipt.item.clone())
                    .or_else(|| retained.then(|| root.recovery())),
                detail: root.detail.clone(),
            }
        })
        .collect();
    SourceMoveOutcome {
        state: if journal
            .roots
            .iter()
            .all(|root| root.phase == RootPhase::TrashCommitted && root.trash_receipt.is_some())
        {
            SourceMoveState::Moved
        } else if needs_recovery
            || journal
                .roots
                .iter()
                .any(|root| root.phase == RootPhase::TrashCommitted)
        {
            SourceMoveState::NeedsRecovery
        } else {
            SourceMoveState::OriginalsRetained
        },
        locations,
    }
}

/// No cleanup journal exists. The sender restarted before detaching any source,
/// so a native Move remains a successful Copy with originals retained.
#[derive(Debug)]
pub struct NoSourceMoveJournal;

impl std::fmt::Display for NoSourceMoveJournal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("No source Move recovery receipt was saved")
    }
}

impl std::error::Error for NoSourceMoveJournal {}

/// Read-only crash/duplicate reconciliation. A saved path can locate and verify
/// an owned recovery payload; it can never authorize another source detachment.
pub fn recover_source_move(
    state_dir: &Path,
    binding: &SourceMoveBinding,
) -> Result<SourceMoveOutcome> {
    let _guard = FINALIZING
        .lock()
        .map_err(|_| anyhow::anyhow!("Source Move recovery is unavailable"))?;
    let Some(directory) = journal_directory(state_dir, false)? else {
        return Err(NoSourceMoveJournal.into());
    };
    let name = binding.journal_name()?;
    reconcile(&load_journal(&directory, &name, binding)?)
}

pub(super) fn reconcile(journal: &Journal) -> Result<SourceMoveOutcome> {
    // Local, short-lived recovery result; the receipt is moved out immediately.
    #[allow(clippy::large_enum_variant)]
    enum RecoveredRoot {
        Original,
        Retained,
        Trashed(TrashReceipt),
        Uncertain { paths: Vec<PathBuf>, detail: String },
    }
    let kinds = manifest_kinds(&journal.manifest);
    let mut result = outcome_from_live(journal);
    let mut committed = 0usize;
    let mut needs_recovery = false;
    for (root, location) in journal.roots.iter().zip(&mut result.locations) {
        if root.phase == RootPhase::Restored {
            // This durable state was written only after exact-identity
            // NOREPLACE rollback succeeded. A raced replacement can have a
            // different identity from the captured Cut, and must remain so.
            location.recovery = None;
            location.detail = root.detail.clone();
            continue;
        }
        if root.phase == RootPhase::TrashCommitted {
            // A durably verified completed Move is historical fact. The user
            // may subsequently empty Trash or remove the empty quarantine.
            // Such changes affect availability of recovery, not completion,
            // and never grant authority over a new file at the original path.
            committed += 1;
            let available: Result<Option<PathBuf>> = (|| {
                let parent = root.pin_parent()?;
                let quarantine = root.pin_quarantine(&parent, &journal.binding)?;
                let plan = root
                    .trash_plan
                    .as_ref()
                    .context("Missing completed Trash plan")?;
                match source_trash::inspect(&quarantine, plan)? {
                    TrashStatus::Committed(receipt) => {
                        ensure!(
                            receipt.plan == *plan && receipt.item_identity == plan.source_identity,
                            "The current Trash item does not match the completed Move"
                        );
                        Ok(Some(receipt.item))
                    }
                    _ => Ok(None),
                }
            })();
            match available {
                Ok(Some(path)) => {
                    location.recovery = Some(path);
                    location.detail =
                        "The completed Move original remains recoverable in Trash".into();
                }
                Ok(None) => {
                    location.recovery = None;
                    location.detail = "The Move completed. Its original was sent to Trash; a current recovery location is no longer available".into();
                }
                Err(error) => {
                    location.recovery = None;
                    location.detail = format!(
                        "The Move completed. Its current Trash recovery location could not be verified: {error:#}"
                    );
                }
            }
            continue;
        }
        let inspected = (|| {
            let parent = root.pin_parent()?;
            if root.quarantine_identity.is_none() {
                ensure!(
                    root.phase == RootPhase::Untouched,
                    "The interrupted source Move has no recovery identity"
                );
                return Ok(RecoveredRoot::Original);
            }
            let quarantine = root.pin_quarantine(&parent, &journal.binding)?;
            if let Some(plan) = &root.trash_plan {
                match source_trash::inspect(&quarantine, plan)? {
                    TrashStatus::Committed(receipt) => {
                        ensure!(
                            receipt.plan == *plan && receipt.item_identity == plan.source_identity,
                            "The recovered Trash receipt changed its source binding"
                        );
                        return Ok(RecoveredRoot::Trashed(receipt));
                    }
                    TrashStatus::NeedsRecovery { paths, detail } => {
                        return Ok(RecoveredRoot::Uncertain { paths, detail });
                    }
                    TrashStatus::Pending => {
                        verify_entry(
                            &quarantine,
                            OsStr::new("payload"),
                            &root.entry,
                            &kinds,
                            true,
                        )?;
                        return Ok(RecoveredRoot::Retained);
                    }
                }
            }
            if !exists(&quarantine, "payload")? {
                // This can be an interrupted intent or completed rollback.
                // Do not touch a replacement now occupying the original name.
                ensure!(
                    root.phase == RootPhase::Untouched
                        || Identity::of(&parent.symlink_metadata(&root.entry.name)?)?
                            == root.entry.metadata.identity,
                    "The recovery payload and the captured original are both absent; no source rename will be retried"
                );
                return Ok(RecoveredRoot::Original);
            }
            verify_entry(
                &quarantine,
                OsStr::new("payload"),
                &root.entry,
                &kinds,
                true,
            )?;
            Ok::<_, anyhow::Error>(RecoveredRoot::Retained)
        })();
        match inspected {
            Ok(RecoveredRoot::Trashed(receipt)) => {
                committed += 1;
                location.recovery = Some(receipt.item);
                location.detail = "The original is recoverable in Trash; recovery did not repeat any source rename".into();
            }
            Ok(RecoveredRoot::Retained) => {
                needs_recovery = true;
                location.recovery = Some(root.recovery());
                location.detail = "The original remains in its verified recovery directory; it has not been sent to Trash".into();
            }
            Ok(RecoveredRoot::Original) => {
                location.recovery = None;
                location.detail = "No source detachment will be retried. The original path was left untouched during recovery".into();
            }
            Ok(RecoveredRoot::Uncertain { paths, detail }) => {
                needs_recovery = true;
                location.recovery = paths.into_iter().next().or_else(|| Some(root.recovery()));
                location.detail = detail;
            }
            Err(error) => {
                needs_recovery = true;
                location.recovery = root.quarantine_identity.as_ref().map(|_| root.recovery());
                location.detail = format!("Retained source recovery requires attention: {error:#}");
            }
        }
    }
    result.state = if committed == journal.roots.len() {
        SourceMoveState::Moved
    } else if committed > 0 || needs_recovery {
        SourceMoveState::NeedsRecovery
    } else {
        SourceMoveState::OriginalsRetained
    };
    Ok(result)
}
