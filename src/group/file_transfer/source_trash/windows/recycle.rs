//! Locate the supported volume and reconcile the exact per-user Recycle Bin item.
use crate::group::file_transfer::source_trash::windows::SCAN_TIME;
use crate::group::file_transfer::source_trash::windows::access::{owner_sid, process_user_sid};
use crate::group::file_transfer::source_trash::windows::paths::{
    DirectoryPins, MAX_NATIVE_PATH, ascii_path_eq, native_identity, open_existing,
    path_from_terminated, pin_directory_path, terminated, validate_component, validate_dos_path,
    verify_payload, wide_path,
};
use crate::group::file_transfer::source_trash::{Identity, TrashPlan, identity, open_absolute_dir};
use anyhow::{Context, Result, ensure};
use cap_std::fs::{Dir, MetadataExt};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Instant;
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_SYSTEM, FILE_SHARE_READ,
    GetDriveTypeW, GetVolumeInformationW, GetVolumePathNameW,
};
use windows::core::PCWSTR;

const MAX_RECYCLE_ENTRIES: usize = 4096;
const LOCAL_FIXED_DRIVE: u32 = 3;

pub(super) struct RecycleParent {
    pub(super) path: PathBuf,
    directory: Dir,
    pub(super) pins: DirectoryPins,
}

pub(super) struct VolumeAnchor {
    pub(super) path: PathBuf,
    directory: Dir,
    pub(super) pins: DirectoryPins,
    user_sid: String,
}

pub(super) fn volume_anchor(quarantine_path: &Path, volume: u64) -> Result<VolumeAnchor> {
    let quarantine_wide = wide_path(quarantine_path)?;
    let mut root_buffer = vec![0u16; MAX_NATIVE_PATH];
    // SAFETY: `quarantine_wide` is a NUL-terminated path that outlives the
    // call, and `root_buffer` holds MAX_NATIVE_PATH u16 units, whose length
    // the binding passes as the buffer size, so the call writes at most
    // root_buffer.len() units into it.
    unsafe { GetVolumePathNameW(PCWSTR(quarantine_wide.as_ptr()), &mut root_buffer) }
        .context("could not establish the quarantine volume root")?;
    let root = path_from_terminated(&root_buffer)?;
    validate_dos_path(&root)?;
    // Mounted folders, remote paths, removable media and 128-bit ReFS file IDs
    // are deliberately unsupported by this 64-bit identity recovery format.
    ensure!(
        root.components().count() == 2,
        "mounted-folder volumes need manual recovery"
    );
    let root_wide = wide_path(&root)?;
    ensure!(
        // SAFETY: `root_wide` is a NUL-terminated path that outlives the call
        // and the API only reads it, returning a drive type value; no buffer is
        // written.
        unsafe { GetDriveTypeW(PCWSTR(root_wide.as_ptr())) } == LOCAL_FIXED_DRIVE,
        "this source volume has no supported local Recycle Bin"
    );
    let mut serial = 0u32;
    let mut filesystem = [0u16; 32];
    // SAFETY: `root_wide` is a NUL-terminated path that outlives the call,
    // `serial` is a live u32 that the call may fill, and `filesystem` is a
    // live 32-unit u16 buffer whose length the binding passes as the buffer
    // size, so the call writes at most filesystem.len() units into it.
    unsafe {
        GetVolumeInformationW(
            PCWSTR(root_wide.as_ptr()),
            None,
            Some(&mut serial),
            None,
            None,
            Some(&mut filesystem),
        )
    }
    .context("could not establish a stable local volume identity")?;
    let filesystem = OsString::from_wide(terminated(&filesystem)?);
    ensure!(
        serial as u64 == volume && filesystem == OsStr::new("NTFS"),
        "recycling recovery requires a matching local NTFS volume"
    );
    let pins = pin_directory_path(&root)?;
    ensure!(
        pins.identity().0 == volume,
        "the volume root identity differs from the quarantine volume"
    );
    let directory = open_absolute_dir(&root, false)?;
    ensure!(
        identity(&directory.dir_metadata()?)? == pins.identity(),
        "the volume root changed"
    );
    Ok(VolumeAnchor {
        path: root,
        directory,
        pins,
        user_sid: process_user_sid()?,
    })
}

pub(super) fn existing_recycle_parent(anchor: &VolumeAnchor) -> Result<Option<RecycleParent>> {
    let root_metadata = match anchor.directory.symlink_metadata("$Recycle.Bin") {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let root_identity = identity(&root_metadata)?;
    let recycle_root = anchor.path.join("$Recycle.Bin");
    let root_pins = pin_directory_path(&recycle_root)?;
    ensure!(
        root_pins.identity() == root_identity && root_identity.0 == anchor.pins.identity().0,
        "the Recycle Bin root does not match the pinned volume"
    );
    let root_handle = root_pins
        .target_handle()
        .context("missing Recycle Bin root")?;
    let root_attributes = native_identity(root_handle)?.1;
    ensure!(
        root_attributes.dwFileAttributes & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0)
            == FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0,
        "the existing Recycle Bin root is not recognizable"
    );
    let root_directory = open_absolute_dir(&recycle_root, false)?;
    ensure!(
        identity(&root_directory.dir_metadata()?)? == root_identity,
        "the Recycle Bin root changed"
    );
    let parent_metadata = match root_directory.symlink_metadata(&anchor.user_sid) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let parent_identity = identity(&parent_metadata)?;
    let path = recycle_root.join(&anchor.user_sid);
    let pins = pin_directory_path(&path)?;
    ensure!(
        pins.identity() == parent_identity && parent_identity.0 == anchor.pins.identity().0,
        "the per-user Recycle Bin does not match the pinned volume"
    );
    let recycle_handle = pins.target_handle().context("missing Recycle Bin pin")?;
    let recycle_owner = owner_sid(recycle_handle)?;
    ensure!(
        recycle_owner == anchor.user_sid || recycle_owner == "S-1-5-32-544",
        "the Recycle Bin parent is not owned by the process user"
    );
    let directory = open_absolute_dir(&path, false)?;
    ensure!(
        identity(&directory.dir_metadata()?)? == pins.identity(),
        "the Recycle Bin parent changed while being opened"
    );
    Ok(Some(RecycleParent {
        path,
        directory,
        pins,
    }))
}

pub(super) fn verify_anchor_plan(anchor: &VolumeAnchor, plan: &TrashPlan) -> Result<()> {
    ensure!(
        ascii_path_eq(&anchor.path, &plan.target)
            && anchor.pins.identity() == plan.target_parent_identity
            && plan.target_parent_identity.0 == plan.source_identity.0,
        "the source volume root no longer matches the recycling recovery plan"
    );
    Ok(())
}

pub(super) struct RecycledItem {
    pub(super) path: PathBuf,
    pub(super) file: File,
}

pub(super) fn find_recycled_item(
    recycle: &RecycleParent,
    expected: Identity,
) -> Result<Option<RecycledItem>> {
    let deadline = Instant::now() + SCAN_TIME;
    let mut found: Option<(PathBuf, File)> = None;
    for (index, entry) in recycle.directory.entries()?.enumerate() {
        ensure!(
            index < MAX_RECYCLE_ENTRIES && Instant::now() < deadline,
            "the bounded Recycle Bin identity scan could not finish"
        );
        let name = entry?.file_name();
        validate_component(&name)?;
        let metadata = recycle.directory.symlink_metadata(&name)?;
        // Other recycled items may themselves be links. They cannot be this
        // validated non-reparse payload, and are never followed or opened.
        if metadata.is_symlink() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        {
            continue;
        }
        if identity(&metadata)? != expected {
            continue;
        }
        ensure!(
            found.is_none(),
            "multiple recycled names match the payload identity"
        );
        let path = recycle.path.join(name);
        let file = open_existing(&path, FILE_SHARE_READ, false)?;
        verify_payload(&file, expected)?;
        found = Some((path, file));
    }
    recycle.pins.revalidate()?;
    if let Some((path, file)) = found {
        verify_payload(&file, expected)?;
        Ok(Some(RecycledItem { path, file }))
    } else {
        Ok(None)
    }
}
