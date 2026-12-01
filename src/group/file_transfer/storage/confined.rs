//! Handle-relative filesystem access and durable metadata writes.
use super::TEMP;
use crate::group::file_transfer::protocol::MAX_MANIFEST;
use anyhow::{Context, Result, bail, ensure};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::{
    ambient_authority,
    fs::{Dir, DirBuilder, File, Metadata, OpenOptions},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    ffi::OsStr,
    io::{Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::Ordering,
};

// An inventory must never request a content-capable handle, even when opening
// a remote or cloud-backed file could hydrate its bytes.
#[cfg(test)]
thread_local! {
    pub(super) static CONTENT_OPENS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub(crate) fn no_links(metadata: &Metadata) -> Result<()> {
    ensure!(
        !metadata.file_type().is_symlink(),
        "Symbolic links cannot be transferred"
    );
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        ensure!(
            metadata.file_attributes() & 0x400 == 0,
            "Reparse points cannot be transferred"
        );
    }
    Ok(())
}

pub(super) fn regular(file: &File, private: bool) -> Result<Metadata> {
    let metadata = file.metadata()?;
    no_links(&metadata)?;
    ensure!(
        metadata.is_file(),
        "Only regular files and folders can be transferred"
    );
    if private {
        #[cfg(unix)]
        {
            use cap_std::fs::MetadataExt;
            ensure!(
                metadata.nlink() == 1,
                "Transfer storage contains an unexpected hard link"
            );
        }
        #[cfg(windows)]
        {
            use cap_fs_ext::MetadataExt;
            ensure!(
                metadata.nlink() == 1,
                "Transfer storage contains an unexpected hard link"
            );
        }
    }
    Ok(metadata)
}

pub(super) fn private_directory(dir: &Dir) -> Result<()> {
    let metadata = dir.dir_metadata()?;
    no_links(&metadata)?;
    ensure!(metadata.is_dir(), "Transfer storage is not a folder");
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        ensure!(
            // SAFETY: the call takes no arguments and only reads the calling process
            // credentials.
            metadata.uid() == unsafe { libc::geteuid() } && metadata.mode() & 0o077 == 0,
            "Transfer storage must be private to the current user"
        );
    }
    Ok(())
}

pub(crate) fn directory(parent: &Dir, name: &OsStr, create: bool) -> Result<Dir> {
    if create {
        match parent.create_dir_with(name, &private_builder()) {
            Ok(()) => sync_dir(parent)?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
    }
    let child = parent.open_dir_nofollow(name)?;
    no_links(&child.dir_metadata()?)?;
    Ok(child)
}

/// Open every component independently with no-follow semantics. In particular,
/// a symlink in an ancestor cannot redirect a later source read or stage write.
pub(crate) fn absolute_directory(path: &Path, create: bool) -> Result<Dir> {
    absolute_directory_with(path, create, false)
}

pub(super) fn source_absolute_directory(path: &Path) -> Result<Dir> {
    absolute_directory_with(path, false, true)
}

/// Open the source root without blocking a later rename of any descendant.
#[cfg(windows)]
fn source_root_directory(path: &Path) -> Result<Dir> {
    use std::os::windows::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .access_mode(0)
        .custom_flags(0x0200_0000) // FILE_FLAG_BACKUP_SEMANTICS
        .share_mode(0x1 | 0x2 | 0x4) // FILE_SHARE_READ | WRITE | DELETE
        .open(path)?;
    Ok(Dir::from_std_file(file))
}

#[cfg(not(windows))]
fn source_root_directory(path: &Path) -> Result<Dir> {
    Ok(Dir::open_ambient_dir(path, ambient_authority())?)
}

/// Capture capabilities allow normal local renames/deletes while a clipboard
/// offer waits for paste. Only metadata operations use these shared handles.
pub(super) fn source_directory(parent: &Dir, name: &OsStr) -> Result<Dir> {
    #[cfg(windows)]
    {
        use cap_std::fs::OpenOptionsExt;
        let mut options = OpenOptions::new();
        options
            // Do not request FILE_READ_DATA: if a racing substitution changes
            // this name from a directory into a cloud file, even the rejected
            // open must remain metadata-only and must not hydrate its bytes.
            .access_mode(0)
            .follow(FollowSymlinks::No)
            // FILE_FLAG_BACKUP_SEMANTICS permits a directory handle.
            .custom_flags(0x0200_0000)
            // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE.
            .share_mode(0x1 | 0x2 | 0x4);
        let file = parent.open_with(name, &options)?;
        let metadata = file.metadata()?;
        no_links(&metadata)?;
        ensure!(metadata.is_dir(), "The copied source is not a folder");
        Ok(Dir::from_std_file(file.into_std()))
    }
    #[cfg(not(windows))]
    {
        let directory = parent.open_dir_nofollow(name)?;
        no_links(&directory.dir_metadata()?)?;
        Ok(directory)
    }
}

fn absolute_directory_with(path: &Path, create: bool, source: bool) -> Result<Dir> {
    ensure!(
        path.is_absolute(),
        "Choose an absolute local file or folder path"
    );
    let mut root = PathBuf::new();
    let mut names = Vec::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => {
                #[cfg(windows)]
                ensure!(
                    matches!(
                        prefix.kind(),
                        std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_)
                    ),
                    "Network and device paths cannot be transferred"
                );
                root.push(prefix.as_os_str());
            }
            Component::RootDir => root.push(component.as_os_str()),
            Component::Normal(name) => names.push(name.to_os_string()),
            _ => bail!("Relative path components cannot be transferred"),
        }
    }
    ensure!(
        !root.as_os_str().is_empty(),
        "Choose an absolute local file or folder path"
    );
    let mut current = if source {
        source_root_directory(&root)?
    } else {
        Dir::open_ambient_dir(root, ambient_authority())?
    };
    for name in names {
        current = if source {
            source_directory(&current, &name)?
        } else {
            directory(&current, &name, create)?
        };
    }
    Ok(current)
}

pub(crate) fn open_file(
    parent: &Dir,
    name: impl AsRef<Path>,
    write: bool,
    create: bool,
) -> Result<File> {
    #[cfg(test)]
    CONTENT_OPENS.with(|count| count.set(count.get() + 1));
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(write)
        .create_new(create)
        .follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.mode(0o600);
        // A malicious source substitution with a FIFO must fail instead of
        // blocking the worker before its opened-handle type check.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = parent.open_with(name, &options)?;
    regular(&file, write || create)?;
    Ok(file)
}

pub(crate) fn sync_dir(dir: &Dir) -> Result<()> {
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        // Linux capability directories use O_PATH, which cannot be fsynced.
        // Reopen the same pinned directory read-only, relative to its handle;
        // setting O_DIRECTORY as a custom flag avoids cap-std's O_PATH-only
        // dir_required mode without introducing an ambient path or following
        // a symlink. Keep the real fsync failure observable to the caller.
        let mut options = OpenOptions::new();
        options
            .read(true)
            .follow(FollowSymlinks::No)
            .custom_flags(libc::O_DIRECTORY);
        dir.open_with(".", &options)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

pub(super) fn write_new(parent: &Dir, name: &str, bytes: &[u8]) -> Result<()> {
    let mut file = open_file(parent, name, true, true)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    sync_dir(parent)
}

pub(crate) fn write_json(parent: &Dir, name: &str, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(
        bytes.len() <= MAX_MANIFEST,
        "Transfer metadata is too large"
    );
    let mut last = None;
    for _ in 0..128 {
        let temporary = format!(
            ".journal-{:x}-{:x}",
            std::process::id(),
            TEMP.fetch_add(1, Ordering::Relaxed)
        );
        match open_file(parent, &temporary, true, true) {
            Ok(mut file) => {
                let result = (|| {
                    file.write_all(&bytes)?;
                    file.sync_all()?;
                    drop(file);
                    // This replacement is restricted to this application's
                    // fixed checkpoint name inside its private directory.
                    parent.rename(&temporary, parent, name)?;
                    sync_dir(parent)
                })();
                if result.is_err() {
                    let _ = parent.remove_file(&temporary);
                }
                return result;
            }
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::AlreadyExists) =>
            {
                last = Some(error)
            }
            Err(error) => return Err(error),
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("Could not create transfer metadata")))
}

pub(crate) fn read_json<T: DeserializeOwned>(parent: &Dir, name: &str, limit: usize) -> Result<T> {
    let file = open_file(parent, name, false, false)?;
    ensure!(
        regular(&file, true)?.len() <= limit as u64,
        "Transfer metadata is too large"
    );
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= limit, "Transfer metadata is too large");
    serde_json::from_slice(&bytes).context("Transfer metadata is damaged")
}

pub(crate) fn exists(parent: &Dir, name: &str) -> Result<bool> {
    match parent.symlink_metadata(name) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

pub(super) fn private_builder() -> DirBuilder {
    #[cfg(unix)]
    {
        use cap_std::fs::DirBuilderExt;
        let mut builder = DirBuilder::new();
        builder.mode(0o700);
        builder
    }
    #[cfg(not(unix))]
    {
        DirBuilder::new()
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
