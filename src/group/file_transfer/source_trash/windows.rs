//! Recoverable Windows recycling of an already verified quarantine payload.
//!
//! The only mutating Shell entry point in this module is the documented
//! `ITransferSource::RecycleItem`. The source path is obtained from the owned
//! quarantine handle, never from `TrashPlan::original`. The durable plan pins
//! the local NTFS volume root. The Shell receives its virtual Recycle Bin item
//! and may initialize its own per-user bin; this module never creates or writes
//! the Recycle Bin's private file format.
//!
//! API contracts:
//! - https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-itransfersource-recycleitem
//! - https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitem-bindtohandler
//! - https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-itransferadvisesink-filefailure
//! - https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-iknownfolder-getshellitem

mod access;
#[cfg(test)]
mod native_tests;
mod paths;
mod recycle;
mod shell;

pub(super) use access::{protect_new_private_directory, verify_private_directory};

use crate::group::file_transfer::source_trash::windows::recycle::{
    existing_recycle_parent, find_recycled_item, verify_anchor_plan, volume_anchor,
};
use crate::group::file_transfer::source_trash::windows::shell::commit_sta;
use crate::group::file_transfer::source_trash::{
    FORMAT, Identity, PAYLOAD, TrashBackend, TrashPlan, TrashReceipt, TrashStatus, identity,
    require_private_dir, validate_plan,
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use cap_std::fs::Dir;
use paths::{handle_path, open_existing, pin_directory_path, verify_payload};
#[cfg(test)]
use paths::{native_identity, ordinary_dos_path};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;
#[cfg(test)]
use std::{os::windows::ffi::OsStrExt, path::Component};
use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};

const SHELL_WAIT: Duration = Duration::from_secs(15);
const SCAN_TIME: Duration = Duration::from_millis(250);

// A timed-out call keeps this lease and its quarantine capability until its
// thread really exits. A hung Shell handler cannot accumulate more workers or
// cause a second operation on the same payload.
static SHELL_RUNNING: AtomicBool = AtomicBool::new(false);

struct ShellLease;

impl ShellLease {
    fn acquire() -> Result<Self> {
        SHELL_RUNNING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .map_err(|_| anyhow!("a previous Windows recycling operation still needs recovery"))?;
        Ok(Self)
    }
}

impl Drop for ShellLease {
    fn drop(&mut self) {
        SHELL_RUNNING.store(false, Ordering::Release);
    }
}

pub(super) fn prepare(
    quarantine: &Dir,
    original: &Path,
    expected: Identity,
    token: &str,
) -> Result<TrashPlan> {
    #[cfg(test)]
    super::require_hosted_native_scope(quarantine)?;
    ensure!(
        !token.is_empty()
            && token.len() <= 128
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'),
        "invalid quarantine recovery token"
    );
    require_private_dir(quarantine)?;
    let quarantine_identity = identity(&quarantine.dir_metadata()?)?;
    ensure!(
        identity(&quarantine.symlink_metadata(PAYLOAD)?)? == expected,
        "quarantine payload identity changed before recycling"
    );
    let quarantine_path = handle_path(quarantine)?;
    let quarantine_pins = pin_directory_path(&quarantine_path)?;
    ensure!(
        quarantine_pins.identity() == quarantine_identity,
        "quarantine path no longer names the owned directory"
    );
    let payload = open_existing(
        &quarantine_path.join(PAYLOAD),
        FILE_SHARE_READ | FILE_SHARE_DELETE,
        false,
    )?;
    verify_payload(&payload, expected)?;
    ensure!(
        expected.0 == quarantine_identity.0,
        "quarantine and payload are on different volumes"
    );
    let anchor = volume_anchor(&quarantine_path, expected.0)?;
    let _existing_recycle = existing_recycle_parent(&anchor)?;
    Ok(TrashPlan {
        format: FORMAT,
        backend: TrashBackend::WindowsRecycle,
        token: token.to_owned(),
        // Display metadata only. No operation in this module opens this path.
        original: original.to_owned(),
        source_identity: expected,
        quarantine_identity,
        target: anchor.path.clone(),
        info: None,
        target_parent_identity: anchor.pins.identity(),
        info_parent_identity: None,
        deletion_date: String::new(),
    })
}

pub(super) fn commit(quarantine: &Dir, plan: &TrashPlan) -> Result<TrashReceipt> {
    #[cfg(test)]
    let native_permit = {
        super::require_hosted_native_scope(quarantine)?;
        super::hosted_native_permit()?
    };
    validate_windows_plan(quarantine, plan, true)?;
    let lease = ShellLease::acquire()?;
    let quarantine = quarantine.try_clone()?;
    let plan = plan.clone();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_cancelled = Arc::clone(&cancelled);
    let (send, receive) = mpsc::sync_channel(1);
    let _worker = std::thread::Builder::new()
        .name("source-recycle-sta".to_owned())
        .spawn(move || {
            let _lease = lease;
            #[cfg(test)]
            let result = super::with_hosted_native_permit(native_permit, || {
                commit_sta(&quarantine, &plan, worker_cancelled)
            });
            #[cfg(not(test))]
            let result = commit_sta(&quarantine, &plan, worker_cancelled);
            // The native phase and its pin/COM cleanup have actually ended.
            // Publish the result only after allowing a subsequent inspector.
            drop(_lease);
            // A detached, late result is rediscovered by exact identity from
            // the durable plan. It must never trigger an original-path retry.
            let _ = send.send(result);
        })
        .context("could not start the Windows recycling worker")?;
    match receive.recv_timeout(SHELL_WAIT) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            cancelled.store(true, Ordering::Release);
            bail!("Windows recycling timed out; the protected quarantine needs recovery")
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            bail!(
                "Windows recycling worker stopped without a verified receipt; recovery is required"
            )
        }
    }
}

pub(super) fn inspect(quarantine: &Dir, plan: &TrashPlan) -> Result<TrashStatus> {
    #[cfg(test)]
    super::require_hosted_native_scope(quarantine)?;
    let recovery_paths = || {
        let mut paths = vec![plan.target.clone()];
        if let Ok(path) = handle_path(quarantine) {
            paths.insert(0, path.join(PAYLOAD));
        }
        paths
    };
    // The Shell may still be processing after the caller's bounded wait. Do
    // not issue another native operation or report a transient absence as a
    // completed recycle while that worker retains the protected path.
    let _lease = match ShellLease::acquire() {
        Ok(lease) => lease,
        Err(_) => {
            return Ok(TrashStatus::NeedsRecovery {
                paths: recovery_paths(),
                detail:
                    "a Windows recycling operation is still active; inspect again after it exits"
                        .to_owned(),
            });
        }
    };
    match inspect_inner(quarantine, plan) {
        Ok(status) => Ok(status),
        Err(error) => Ok(TrashStatus::NeedsRecovery {
            paths: recovery_paths(),
            detail: format!("Windows recycling could not be verified: {error:#}"),
        }),
    }
}

fn inspect_inner(quarantine: &Dir, plan: &TrashPlan) -> Result<TrashStatus> {
    validate_windows_plan(quarantine, plan, false)?;
    let quarantine_path = handle_path(quarantine)?;
    let quarantine_pins = pin_directory_path(&quarantine_path)?;
    ensure!(
        quarantine_pins.identity() == plan.quarantine_identity,
        "quarantine path identity changed"
    );
    let anchor = volume_anchor(&quarantine_path, plan.source_identity.0)?;
    verify_anchor_plan(&anchor, plan)?;
    let payload = match quarantine.symlink_metadata(PAYLOAD) {
        Ok(metadata) => Some(identity(&metadata)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let recycle = existing_recycle_parent(&anchor)?;
    let recycled = match &recycle {
        Some(recycle) => find_recycled_item(recycle, plan.source_identity)?,
        None => None,
    };
    match (payload, recycled) {
        (Some(actual), None) if actual == plan.source_identity => Ok(TrashStatus::Pending),
        (None, Some(item)) => {
            ensure_payload_absent(quarantine)?;
            verify_payload(&item.file, plan.source_identity)?;
            Ok(TrashStatus::Committed(TrashReceipt {
                plan: plan.clone(),
                item: item.path,
                item_identity: plan.source_identity,
            }))
        }
        (Some(_), _) => bail!("a conflicting payload or Recycle Bin identity requires recovery"),
        (None, None) => bail!("the payload is absent and no exact recycled identity was found"),
    }
}

fn validate_windows_plan(quarantine: &Dir, plan: &TrashPlan, payload: bool) -> Result<()> {
    ensure!(
        plan.format == FORMAT
            && plan.backend == TrashBackend::WindowsRecycle
            && plan.info.is_none()
            && plan.info_parent_identity.is_none(),
        "invalid Windows recycling recovery plan"
    );
    validate_plan(quarantine, plan, payload)?;
    require_private_dir(quarantine)?;
    ensure!(
        identity(&quarantine.dir_metadata()?)? == plan.quarantine_identity,
        "owned quarantine identity does not match the recovery plan"
    );
    Ok(())
}

fn ensure_payload_absent(quarantine: &Dir) -> Result<()> {
    match quarantine.symlink_metadata(PAYLOAD) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error).context("could not verify the quarantined payload's absence"),
        Ok(_) => bail!("the quarantine still contains a payload; recycling is unverified"),
    }
}

#[cfg(test)]
fn require_hosted_guards() -> Result<()> {
    ensure!(
        std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true")
            && std::env::var("RUNNER_ENVIRONMENT").as_deref() == Ok("github-hosted")
            && std::env::var("DESK_SWITCH_NATIVE_CLIPBOARD_TEST").as_deref() == Ok("1"),
        "native recycling fixtures require an explicitly authorized disposable hosted runner"
    );
    Ok(())
}

#[cfg(test)]
pub(super) fn require_test_quarantine_scope(directory: &Dir, fixture: &Path) -> Result<()> {
    require_hosted_guards()?;
    let fixture = fixture.canonicalize()?;
    let fixture = ordinary_dos_path(&fixture.as_os_str().encode_wide().collect::<Vec<_>>())?;
    let path = handle_path(directory)?;
    let relative = path
        .strip_prefix(&fixture)
        .context("the native quarantine handle is outside the authorized fresh fixture")?;
    ensure!(
        relative.components().next().is_some()
            && relative
                .components()
                .all(|component| matches!(component, Component::Normal(_))),
        "native tests may mutate only a child of their fresh fixture"
    );
    let fixture_pins = pin_directory_path(&fixture)?;
    let directory_pins = pin_directory_path(&path)?;
    let actual = identity(&directory.dir_metadata()?)?;
    ensure!(
        directory_pins.identity() == actual
            && native_identity(directory)?.0 == actual
            && fixture_pins.identity().0 == actual.0,
        "the scoped native quarantine handle changed identity or volume"
    );
    Ok(())
}
