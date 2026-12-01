//! Pin native file identities and normalize confined clipboard cache paths.
use crate::group::clipboard_files::provider::NativeConsumer;
use crate::group::clipboard_files::windows::cloud::REPARSE;
use anyhow::{Result, bail, ensure};
use std::ffi::{OsString, c_void};
use std::fs::{self, File};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Component, Path, PathBuf};
use std::ptr;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Identity {
    pub(super) volume: u32,
    pub(super) file: i64,
    pub(super) size: u64,
    pub(super) written: u64,
}
#[repr(C)]
#[derive(Default)]
struct FileTime {
    low: u32,
    high: u32,
}
impl FileTime {
    fn value(&self) -> u64 {
        u64::from(self.low) | (u64::from(self.high) << 32)
    }
}
#[repr(C)]
#[derive(Default)]
struct HandleInfo {
    attributes: u32,
    created: FileTime,
    accessed: FileTime,
    written: FileTime,
    volume: u32,
    size_high: u32,
    size_low: u32,
    links: u32,
    index_high: u32,
    index_low: u32,
}
#[link(name = "kernel32")]
// SAFETY: The declarations below match the documented `kernel32.dll` exports
// with the `WINAPI` (`extern "system"`) calling convention and the exact
// argument and return types those exports use, so the linker binds the real
// functions.
unsafe extern "system" {
    fn CreateFileW(
        path: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        disposition: u32,
        flags: u32,
        template: *mut c_void,
    ) -> *mut c_void;
    fn GetFileInformationByHandle(handle: *mut c_void, info: *mut HandleInfo) -> i32;
    fn OpenProcess(access: u32, inherit: i32, id: u32) -> *mut c_void;
    fn GetProcessTimes(
        handle: *mut c_void,
        created: *mut FileTime,
        exit: *mut FileTime,
        kernel: *mut FileTime,
        user: *mut FileTime,
    ) -> i32;
    fn CloseHandle(handle: *mut c_void) -> i32;
}
pub(super) fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain(Some(0)).collect()
}
pub(super) fn attributes(path: &Path) -> Result<(File, Identity)> {
    let name = wide(path);
    // Metadata-only access plus OPEN_REPARSE_POINT never hydrates a placeholder.
    // SAFETY: `name` is a NUL-terminated UTF-16 path that outlives the call, the
    // flags request metadata-only access with OPEN_REPARSE_POINT so no placeholder
    // is hydrated, and a valid result is a handle this function owns.
    let handle = unsafe {
        CreateFileW(
            name.as_ptr(),
            0x80,
            7,
            ptr::null(),
            3,
            0x0220_0000,
            ptr::null_mut(),
        )
    };
    ensure!(
        handle as isize != -1,
        "Could not inspect the native clipboard cache"
    );
    // SAFETY: `handle` is the unique handle returned by the successful
    // `CreateFileW` above, and the `File` wrapper takes that ownership and closes
    // it exactly once when it is dropped.
    let file = unsafe { File::from_raw_handle(handle) };
    Ok((file.try_clone()?, identity(&file)?))
}
pub(super) fn identity(file: &File) -> Result<Identity> {
    let mut info = HandleInfo::default();
    ensure!(
        // SAFETY: `file` owns a live file handle and `info` is a live, writable
        // `repr(C)` structure with the `BY_HANDLE_FILE_INFORMATION` layout the call
        // fills in.
        unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } != 0,
        "Could not identify a native clipboard file"
    );
    Ok(Identity {
        volume: info.volume,
        file: (u64::from(info.index_low) | (u64::from(info.index_high) << 32)) as i64,
        size: u64::from(info.size_low) | (u64::from(info.size_high) << 32),
        written: info.written.value(),
    })
}
pub(super) fn native_consumer(id: u32, operation: &str) -> Option<NativeConsumer> {
    if id == 0 || id == std::process::id() {
        return None;
    }
    // SAFETY: `id` is the consumer's process id and the call requests only
    // PROCESS_QUERY_LIMITED_INFORMATION with no handle inheritance, so the
    // returned handle is used only to read the process times and is then closed.
    let handle = unsafe { OpenProcess(0x1000, 0, id) };
    if handle.is_null() {
        return None;
    }
    let mut created = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: `handle` is the live process handle opened above and the four
    // `FileTime` locals are live, writable structures with the FILETIME layout
    // the call fills in.
    let valid = unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) };
    // SAFETY: `handle` was opened by `OpenProcess` in this function, is stored
    // nowhere else, and is closed exactly once here.
    unsafe { CloseHandle(handle) };
    (valid != 0 && created.value() != 0).then(|| NativeConsumer {
        process_id: id,
        started: created.value(),
        operation_id: operation.to_owned(),
    })
}
pub(super) fn safe_cache_base(base: &Path) -> Result<PathBuf> {
    ensure!(
        base.is_absolute(),
        "The file clipboard cache must be local and absolute"
    );
    let mut path = PathBuf::new();
    for component in base.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => path.push(component),
            Component::Normal(name) => {
                path.push(name);
                match fs::create_dir(&path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => return Err(error.into()),
                }
                let metadata = fs::symlink_metadata(&path)?;
                ensure!(
                    metadata.is_dir() && metadata.file_attributes() & REPARSE == 0,
                    "The file clipboard cache cannot use redirected directories"
                );
            }
            _ => bail!("The file clipboard cache path is invalid"),
        }
    }
    Ok(path.canonicalize()?)
}
pub(super) fn nonce() -> Result<Vec<u8>> {
    let keys = snow::Builder::new(crate::config::NOISE.parse()?).generate_keypair()?;
    Ok(keys.private[..16].to_vec())
}
pub(super) fn joined(root: &Path, components: &[String]) -> PathBuf {
    components
        .iter()
        .fold(root.to_path_buf(), |path, name| path.join(name))
}
pub(super) fn normalized(path: &Path) -> String {
    path.to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('/', "\\")
        .to_ascii_lowercase()
}
pub(super) fn inside(path: &Path, root: &Path) -> bool {
    let path = normalized(path);
    let root = normalized(root);
    path == root
        || path
            .strip_prefix(&root)
            .is_some_and(|tail| tail.starts_with('\\'))
}
pub(super) fn clipboard_path(path: &Path) -> PathBuf {
    // canonicalize() uses the extended Win32 spelling. CF_HDROP deliberately
    // accepts only safe local-drive paths, so publish the equivalent DOS path
    // without relaxing its device/UNC namespace rejection.
    let units = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if units.starts_with(&[92, 92, 63, 92])
        && units.len() >= 7
        && (units[4] as u8).is_ascii_alphabetic()
        && units[4] <= 127
        && units[5] == 58
        && units[6] == 92
    {
        return PathBuf::from(OsString::from_wide(&units[4..]));
    }
    path.to_path_buf()
}
pub(super) fn source_identity(token: &[u8], index: usize) -> Vec<u8> {
    let mut bytes = b"DSCF".to_vec();
    bytes.extend_from_slice(token);
    bytes.extend_from_slice(&(index as u32).to_le_bytes());
    bytes
}
pub(super) fn decode_identity(bytes: &[u8], token: &[u8], count: usize) -> Option<usize> {
    if bytes.len() != 24 || &bytes[..4] != b"DSCF" || &bytes[4..20] != token {
        return None;
    }
    let index = u32::from_le_bytes(bytes[20..24].try_into().ok()?) as usize;
    (index < count).then_some(index)
}
