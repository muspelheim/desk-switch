//! Detach a verified root once and hand it off to recoverable platform Trash.
use super::{
    captured::{Identity, identity_tuple, verify_entry},
    journal::{Journal, QuarantineOwner, RootPhase, persist_root, trash_token},
    rename::rename_no_replace,
};
use crate::group::file_transfer::{
    protocol, source_trash,
    storage::confined::{directory, private_builder, private_directory, sync_dir, write_new},
};
use anyhow::{Result, ensure};
use cap_std::fs::Dir;
use std::{collections::BTreeMap, ffi::OsStr};

#[cfg(test)]
thread_local! {
    pub(super) static BEFORE_RENAME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    pub(super) static AFTER_RENAME: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn detach_root(
    journals: &Dir,
    name: &str,
    journal: &mut Journal,
    index: usize,
    kinds: &BTreeMap<Vec<String>, protocol::Kind>,
) -> Result<()> {
    let binding = journal.binding.clone();
    let root = &mut journal.roots[index];
    let parent = root.pin_parent()?;
    root.entry
        .metadata
        .check(&parent.symlink_metadata(&root.entry.name)?, false)?;
    // A collision never reuses an earlier directory, regardless of its name.
    parent.create_dir_with(&root.quarantine, &private_builder())?;
    let quarantine = directory(&parent, OsStr::new(&root.quarantine), false)?;
    source_trash::protect_new_private_dir(&quarantine)?;
    private_directory(&quarantine)?;
    // Inherited Windows permissions can be broader than the current user.
    // Reject that newly created, still-empty directory before moving any source.
    source_trash::require_private_dir(&quarantine)?;
    let identity = Identity::of(&quarantine.dir_metadata()?)?;
    write_new(
        &quarantine,
        "owner.json",
        &serde_json::to_vec(&QuarantineOwner::new(&binding, root, identity.clone()))?,
    )?;
    sync_dir(&parent)?;
    root.quarantine_identity = Some(identity);
    root.phase = RootPhase::Intent;
    root.detail = "Source detachment started; recovery will not repeat it".into();
    persist_root(journals, name, journal, index)?;
    let root = &mut journal.roots[index];
    #[cfg(test)]
    BEFORE_RENAME.with(|hook| {
        if let Some(action) = hook.borrow_mut().take() {
            action();
        }
    });
    if let Err(error) = rename_no_replace(
        &parent,
        OsStr::new(&root.entry.name),
        &quarantine,
        OsStr::new("payload"),
        &root.entry.metadata.identity,
    ) {
        // Ordinary atomic failure did not detach anything. Pending/interrupted
        // operations remain ambiguous durable intent for later reconciliation.
        if error.downcast_ref::<std::io::Error>().is_some_and(|error| {
            !matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            )
        }) {
            root.phase = RootPhase::Untouched;
        }
        return Err(error);
    }
    #[cfg(test)]
    AFTER_RENAME.with(|hook| {
        if let Some(action) = hook.borrow_mut().take() {
            action();
        }
    });
    sync_dir(&parent)?;
    sync_dir(&quarantine)?;
    match verify_entry(&quarantine, OsStr::new("payload"), &root.entry, kinds, true) {
        Ok(()) => {
            root.phase = RootPhase::Retained;
            root.detail = "The destination Move completed. The original is retained here for recovery; it has not been sent to Trash".into();
        }
        Err(error) => {
            // A Unix source name can be exchanged between the precheck and
            // rename. Keep every captured byte. Immediate rollback is allowed
            // only into an atomically absent original name, never by replace.
            let restore = (|| {
                let actual = Identity::of(&quarantine.symlink_metadata("payload")?)?;
                rename_no_replace(
                    &quarantine,
                    OsStr::new("payload"),
                    &parent,
                    OsStr::new(&root.entry.name),
                    &actual,
                )?;
                sync_dir(&parent)?;
                sync_dir(&quarantine)?;
                ensure!(
                    Identity::of(&parent.symlink_metadata(&root.entry.name)?)? == actual,
                    "The restored source changed identity"
                );
                Ok::<_, anyhow::Error>(())
            })();
            match restore {
                Ok(()) => {
                    root.phase = RootPhase::Restored;
                    root.detail = format!(
                        "The changed source was restored without overwriting any file: {error:#}"
                    );
                }
                Err(restore_error) => {
                    root.phase = RootPhase::NeedsRecovery;
                    root.detail = format!(
                        "A changed source was retained for recovery. Verification: {error:#}. Safe restore: {restore_error:#}"
                    );
                }
            }
        }
    }
    persist_root(journals, name, journal, index)
}

pub(super) fn handoff_to_trash(
    journals: &Dir,
    name: &str,
    journal: &mut Journal,
    index: usize,
) -> Result<()> {
    let binding = journal.binding.clone();
    let root = &journal.roots[index];
    let parent = root.pin_parent()?;
    let quarantine = root.pin_quarantine(&parent, &binding)?;
    let plan = source_trash::prepare(
        &quarantine,
        &root.original(),
        identity_tuple(&root.entry.metadata.identity),
        &trash_token(&binding, index),
    )?;
    ensure!(
        plan.original == root.original()
            && plan.source_identity == identity_tuple(&root.entry.metadata.identity)
            && Some(plan.quarantine_identity)
                == root.quarantine_identity.as_ref().map(identity_tuple)
            && plan.token == trash_token(&binding, index),
        "The prepared Trash handoff does not match the verified source"
    );
    journal.roots[index].trash_plan = Some(plan.clone());
    journal.roots[index].phase = RootPhase::TrashIntent;
    persist_root(journals, name, journal, index)?;
    let receipt = source_trash::commit(&quarantine, &plan)?;
    ensure!(
        receipt.plan == plan
            && receipt.item_identity == plan.source_identity
            && receipt.item.is_absolute(),
        "The Trash completion receipt does not match the verified source"
    );
    let root = &mut journal.roots[index];
    root.trash_receipt = Some(receipt);
    root.phase = RootPhase::TrashCommitted;
    root.detail =
        "The native destination Move completed and the original is recoverable in Trash".into();
    persist_root(journals, name, journal, index)
}
