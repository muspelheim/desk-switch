//! Native handle-relative renames that never overwrite the destination.
use super::captured::Identity;
#[cfg(not(any(windows, target_os = "linux")))]
use anyhow::bail;
use anyhow::{Context, Result, ensure};
use cap_std::fs::Dir;
use std::{ffi::OsStr, path::Path};

/// Shared recoverable-rename primitive for the platform Trash handoff. Callers
/// must verify the moved identity afterwards; Linux's name-based primitive can
/// capture a source substitution even though its target is never overwritten.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn rename_for_trash(
    from: &Dir,
    source: &OsStr,
    to: &Dir,
    target: &OsStr,
    expected: (u64, u64),
) -> Result<()> {
    rename_no_replace(
        from,
        source,
        to,
        target,
        &Identity {
            device: expected.0,
            inode: expected.1,
        },
    )
}

fn single_component(name: &OsStr) -> Result<()> {
    let mut components = Path::new(name).components();
    ensure!(
        matches!(components.next(), Some(std::path::Component::Normal(_)))
            && components.next().is_none(),
        "A source Move rename must name one local path component"
    );
    Ok(())
}

/// Shared no-clobber primitive for sync stages and recoverable versions.
pub(crate) fn move_no_replace(from: &Dir, source: &OsStr, to: &Dir, target: &OsStr) -> Result<()> {
    // macOS has this primitive, but source Move stays disabled there because no
    // recoverable Trash handoff exists; see `rename_no_replace` below.
    #[cfg(target_os = "macos")]
    let result = rename_exclusive(from, source, to, target);
    #[cfg(not(target_os = "macos"))]
    let result = {
        let metadata = from
            .symlink_metadata(source)
            .context("Reading the confined rename source")?;
        let expected = Identity::of(&metadata).context("Identifying the confined rename source")?;
        rename_no_replace(from, source, to, target, &expected)
    };
    result.context("Completing the confined no-replace rename")
}

#[cfg(target_os = "linux")]
pub(super) fn rename_no_replace(
    from: &Dir,
    source: &OsStr,
    to: &Dir,
    target: &OsStr,
    _expected: &Identity,
) -> Result<()> {
    rename_exclusive(from, source, to, target)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn rename_exclusive(from: &Dir, source: &OsStr, to: &Dir, target: &OsStr) -> Result<()> {
    single_component(source)?;
    single_component(target)?;
    use std::{
        ffi::CString,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    let source = CString::new(source.as_bytes())?;
    let target = CString::new(target.as_bytes())?;
    // Both names are single, locally captured/generated components relative to
    // pinned directories. Linux NOREPLACE and macOS EXCL fail atomically on
    // every collision.
    // SAFETY: both names are NUL-terminated C strings that outlive the call,
    // and the directory descriptors stay open for its duration.
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            from.as_raw_fd(),
            source.as_ptr(),
            to.as_raw_fd(),
            target.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    // SAFETY: both names are NUL-terminated C strings that outlive the call,
    // and the directory descriptors stay open for its duration.
    #[cfg(target_os = "macos")]
    let result = unsafe {
        libc::renameatx_np(
            from.as_raw_fd(),
            source.as_ptr(),
            to.as_raw_fd(),
            target.as_ptr(),
            libc::RENAME_EXCL,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error().into())
    }
}

#[cfg(windows)]
pub(super) fn rename_no_replace(
    from: &Dir,
    source: &OsStr,
    to: &Dir,
    target: &OsStr,
    expected: &Identity,
) -> Result<()> {
    single_component(source)?;
    single_component(target)?;
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::{OpenOptions, OpenOptionsExt};
    use std::{
        ffi::c_void,
        mem::{offset_of, size_of},
        os::windows::{ffi::OsStrExt, io::AsRawHandle},
    };

    #[repr(C)]
    struct RenameInfo {
        flags: u32,
        root_directory: *mut c_void,
        file_name_length: u32,
        file_name: [u16; 1],
    }
    #[repr(C)]
    struct IoStatusBlock {
        status_or_pointer: usize,
        information: usize,
    }
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtSetInformationFile(
            file: *mut c_void,
            status: *mut IoStatusBlock,
            info: *const c_void,
            size: u32,
            class: i32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    let mut options = OpenOptions::new();
    // DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE; no FILE_READ_DATA is needed
    // for the exact-handle rename. All reparse points fail no-follow checks.
    // Deliberately omit FILE_FLAG_OVERLAPPED: cap-primitives 4.0.3 maps this
    // open to FILE_SYNCHRONOUS_IO_NONALERT. This owned synchronous handle and
    // NtSetInformationFile keep the IO status/name buffers valid until return;
    // an asynchronous or externally supplied handle must never enter here.
    options
        .access_mode(0x0001_0000 | 0x80 | 0x0010_0000)
        .share_mode(0x1 | 0x2 | 0x4)
        .custom_flags(0x0200_0000)
        .follow(FollowSymlinks::No);
    let source_handle = from.open_with(Path::new(source), &options)?;
    ensure!(
        Identity::of(&source_handle.metadata()?)? == *expected,
        "The original source was replaced before Move"
    );
    let wide = target.encode_wide().collect::<Vec<_>>();
    let header = offset_of!(RenameInfo, file_name);
    let bytes = header + (wide.len() + 1) * size_of::<u16>();
    let mut aligned = vec![
        0usize;
        bytes
            .div_ceil(size_of::<usize>())
            .max(size_of::<RenameInfo>().div_ceil(size_of::<usize>()))
    ];
    let info = aligned.as_mut_ptr().cast::<RenameInfo>();
    // The zeroed, usize-aligned allocation includes the complete variable tail.
    // flags=0 means ReplaceIfExists=false. RootDirectory pins the target instead
    // of resolving an ambient absolute path that another process could replace.
    // SAFETY: `info` points at the zeroed, usize-aligned allocation that also
    // holds the variable tail, so every field write stays in bounds.
    unsafe {
        (*info).root_directory = to.as_raw_handle();
        (*info).file_name_length = u32::try_from(wide.len() * size_of::<u16>())?;
        std::ptr::copy_nonoverlapping(
            wide.as_ptr(),
            std::ptr::addr_of_mut!((*info).file_name).cast::<u16>(),
            wide.len(),
        );
    }
    let mut completion = IoStatusBlock {
        status_or_pointer: 0,
        information: 0,
    };
    // FILE_RENAME_INFORMATION documents both no-replace behavior and a target
    // name relative to RootDirectory. FileRenameInformation is class 10:
    // https://learn.microsoft.com/windows-hardware/drivers/ddi/ntifs/ns-ntifs-_file_rename_information
    // SAFETY: the information buffer is the live allocation prepared above and
    // the file handle stays open for the duration of the call.
    let status = unsafe {
        NtSetInformationFile(
            source_handle.as_raw_handle(),
            &mut completion,
            info.cast(),
            u32::try_from(bytes)?,
            10,
        )
    };
    if status == 0 {
        Ok(())
    } else if status > 0 {
        Err(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            "The native source rename has no synchronous completion receipt",
        )
        .into())
    } else {
        // A pending/unsupported native operation is not a completion receipt.
        // The durable intent remains available for read-only reconciliation.
        Err(
            // SAFETY: the call takes a status code and returns a plain error number
            // without touching memory.
            std::io::Error::from_raw_os_error(unsafe { RtlNtStatusToDosError(status) } as i32),
        )
        .with_context(|| format!("Native confined rename failed with status {status:#x}"))
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
pub(super) fn rename_no_replace(
    _from: &Dir,
    _source: &OsStr,
    _to: &Dir,
    _target: &OsStr,
    _expected: &Identity,
) -> Result<()> {
    bail!("This platform cannot safely finalize source Move; the originals were retained")
}
