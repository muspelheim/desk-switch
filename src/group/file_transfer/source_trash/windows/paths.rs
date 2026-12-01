//! Open and pin ordinary Windows paths without following reparse points.
use crate::group::file_transfer::source_trash::Identity;
use anyhow::{Context, Result, bail, ensure};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf, Prefix};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateFileW, FILE_ATTRIBUTE_DIRECTORY,
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_MODE,
    FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, GetFinalPathNameByHandleW,
    OPEN_EXISTING, READ_CONTROL, VOLUME_NAME_DOS,
};
use windows::core::PCWSTR;

pub(super) const MAX_NATIVE_PATH: usize = 32768;
// Shell parsing of extended-length paths is not a reliable contract. Leave
// these payloads quarantined instead of converting an ambiguous path.
const MAX_SHELL_PATH: usize = 259;

struct DirectoryPin {
    file: File,
    identity: Identity,
}

pub(super) struct DirectoryPins {
    entries: Vec<DirectoryPin>,
}

impl DirectoryPins {
    pub(super) fn target_handle(&self) -> Option<&File> {
        self.entries.last().map(|pin| &pin.file)
    }

    pub(super) fn identity(&self) -> Identity {
        self.entries
            .last()
            .expect("directory pins include their root")
            .identity
    }

    pub(super) fn revalidate(&self) -> Result<()> {
        for pin in &self.entries {
            let (actual, information) = native_identity(&pin.file)?;
            ensure!(
                actual == pin.identity
                    && information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
                "a protected path ancestor changed identity"
            );
        }
        Ok(())
    }
}

pub(super) fn pin_directory_path(path: &Path) -> Result<DirectoryPins> {
    validate_dos_path(path)?;
    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        bail!("a protected absolute drive path is required")
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("only ordinary local drive paths can be pinned")
    };
    ensure!(
        matches!(components.next(), Some(Component::RootDir)),
        "missing drive root"
    );
    let mut current = PathBuf::from(format!("{}:\\", char::from(letter)));
    let mut entries = Vec::new();
    let file = open_existing(&current, FILE_SHARE_READ, true)?;
    let (root_identity, _) = native_identity(&file)?;
    entries.push(DirectoryPin {
        file,
        identity: root_identity,
    });
    for component in components {
        let Component::Normal(name) = component else {
            bail!("a protected path contains a non-normal component")
        };
        validate_component(name)?;
        current.push(name);
        let file = open_existing(&current, FILE_SHARE_READ, true)?;
        let (identity, _) = native_identity(&file)?;
        ensure!(
            identity.0 == root_identity.0,
            "a protected path crosses a volume boundary"
        );
        entries.push(DirectoryPin { file, identity });
    }
    Ok(DirectoryPins { entries })
}

pub(super) fn open_existing(
    path: &Path,
    sharing: FILE_SHARE_MODE,
    directory: bool,
) -> Result<File> {
    let wide = wide_path(path)?;
    // SAFETY: `wide` is a NUL-terminated path that outlives the call, the
    // requested access and sharing are fixed for this call, and no security
    // attributes are supplied, so the call cannot inherit or leak a handle.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            FILE_READ_ATTRIBUTES.0 | READ_CONTROL.0,
            sharing,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
    }
    .context("could not protect an existing filesystem object")?;
    // Ownership is transferred exactly once; std::fs::File closes the handle
    // on every error and on normal return.
    // SAFETY: The handle was just created by CreateFileW and is not used by
    // any other owner, so ownership of that single handle is transferred to
    // the returned File, whose Drop closes it exactly once on every path.
    let file = unsafe { File::from_raw_handle(handle.0) };
    let (_, information) = native_identity(&file)?;
    ensure!(
        !directory || information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0,
        "a protected path ancestor is not a directory"
    );
    Ok(file)
}

pub(super) fn native_identity(
    file: &impl AsRawHandle,
) -> Result<(Identity, BY_HANDLE_FILE_INFORMATION)> {
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: `file` owns a live handle that stays open across the call, and
    // `information` is a live, writable structure of the exact native size
    // that the call fills; the handle is only read, never closed here.
    unsafe { GetFileInformationByHandle(HANDLE(file.as_raw_handle()), &mut information) }
        .context("could not read the filesystem object's stable identity")?;
    ensure!(
        information.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 == 0,
        "reparse points are not supported in recycling paths"
    );
    let index = ((information.nFileIndexHigh as u64) << 32) | information.nFileIndexLow as u64;
    ensure!(
        index != 0,
        "the filesystem object has no usable file identity"
    );
    Ok((
        (information.dwVolumeSerialNumber as u64, index),
        information,
    ))
}

pub(super) fn verify_payload(file: &File, expected: Identity) -> Result<()> {
    let (actual, information) = native_identity(file)?;
    ensure!(
        actual == expected,
        "the payload's volume/file identity does not match"
    );
    ensure!(
        information.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0
            || information.nNumberOfLinks == 1,
        "a multiply-linked payload cannot be recycled unambiguously"
    );
    Ok(())
}

/// Reopen the exact object for an ACL mutation. ReOpenFile cannot elevate a
/// read-only capability to WRITE_DAC, so resolve the bounded DOS path from the
/// owned handle and request the security access directly. Callers verify the
/// file identity again before changing anything.
pub(super) fn reopen_for_security(file: &impl AsRawHandle, access: u32) -> Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    let path = handle_path(file)?;
    let opened = std::fs::OpenOptions::new()
        .access_mode(access)
        .share_mode(FILE_SHARE_READ.0 | FILE_SHARE_WRITE.0 | FILE_SHARE_DELETE.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
        .open(&path)?;
    Ok(opened)
}

pub(super) fn handle_path(file: &impl AsRawHandle) -> Result<PathBuf> {
    let mut path = vec![0u16; MAX_NATIVE_PATH];
    // SAFETY: `file` owns a live handle that stays open across the call, and
    // `path` holds MAX_NATIVE_PATH u16 units whose length the binding passes
    // as the buffer size, so the call writes at most path.len() units and
    // returns the number of units written.
    let length = unsafe {
        GetFinalPathNameByHandleW(
            HANDLE(file.as_raw_handle()),
            &mut path,
            windows::Win32::Storage::FileSystem::GETFINALPATHNAMEBYHANDLE_FLAGS(
                FILE_NAME_NORMALIZED.0 | VOLUME_NAME_DOS.0,
            ),
        )
    } as usize;
    ensure!(
        length != 0 && length < path.len(),
        "the owned handle has no bounded DOS path"
    );
    path.truncate(length);
    ordinary_dos_path(&path)
}

pub(super) fn ordinary_dos_path(wide: &[u16]) -> Result<PathBuf> {
    let prefix: Vec<u16> = "\\\\?\\".encode_utf16().collect();
    let wide = wide.strip_prefix(prefix.as_slice()).unwrap_or(wide);
    let path = PathBuf::from(OsString::from_wide(wide));
    validate_dos_path(&path)?;
    Ok(path)
}

pub(super) fn validate_dos_path(path: &Path) -> Result<()> {
    let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    ensure!(
        !wide.is_empty() && wide.len() <= MAX_SHELL_PATH && !wide.contains(&0),
        "the filesystem path is not supported by the bounded Shell parser"
    );
    let mut components = path.components();
    ensure!(
        matches!(components.next(), Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::Disk(_)))
            && matches!(components.next(), Some(Component::RootDir)),
        "only ordinary absolute local drive paths are supported"
    );
    for component in components {
        let Component::Normal(name) = component else {
            bail!("path contains a non-normal component")
        };
        validate_component(name)?;
    }
    Ok(())
}

pub(super) fn validate_component(name: &OsStr) -> Result<()> {
    let wide: Vec<u16> = name.encode_wide().collect();
    ensure!(
        !wide.is_empty()
            && wide != [b'.' as u16]
            && wide != [b'.' as u16, b'.' as u16]
            && !matches!(wide.last(), Some(value) if *value == b'.' as u16 || *value == b' ' as u16)
            && !wide.iter().any(
                |value| *value < 32 || [b'\\' as u16, b'/' as u16, b':' as u16].contains(value)
            ),
        "a filesystem name cannot be passed unambiguously to the Shell"
    );
    if let Some(name) = name.to_str() {
        let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
        let numbered = stem
            .strip_prefix("COM")
            .or_else(|| stem.strip_prefix("LPT"))
            .is_some_and(|number| {
                matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            });
        ensure!(
            !matches!(
                stem.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            ) && !numbered,
            "DOS device-name aliases are not supported in recycling paths"
        );
    }
    Ok(())
}

pub(super) fn wide_path(path: &Path) -> Result<Vec<u16>> {
    validate_dos_path(path)?;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    wide.push(0);
    Ok(wide)
}

pub(super) fn ascii_path_eq(left: &Path, right: &Path) -> bool {
    // The only use is the ASCII volume-root/$Recycle.Bin/SID parent. Unicode
    // case folding or alternate namespace aliases are not accepted.
    match (left.to_str(), right.to_str()) {
        (Some(left), Some(right)) if left.is_ascii() && right.is_ascii() => {
            left.eq_ignore_ascii_case(right)
        }
        _ => false,
    }
}

pub(super) fn terminated(buffer: &[u16]) -> Result<&[u16]> {
    let end = buffer
        .iter()
        .position(|value| *value == 0)
        .context("unterminated Windows string")?;
    Ok(&buffer[..end])
}

pub(super) fn path_from_terminated(buffer: &[u16]) -> Result<PathBuf> {
    ordinary_dos_path(terminated(buffer)?)
}
