//! Verify cached bytes, move destinations and pinned source identities.
use crate::group::clipboard_files::provider::PasteSession;
use crate::group::clipboard_files::windows::cloud::BLOCK;
use crate::group::clipboard_files::windows::cloud::paths::{attributes, identity, inside, joined};
use crate::group::clipboard_files::windows::cloud::worker::Work;
use crate::group::file_transfer::protocol::{self, DescriptorKind};
use anyhow::{Context, Result, bail, ensure};
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

pub(super) fn branch(description: &protocol::Description, index: usize) -> Vec<usize> {
    let path = &description.entries[index].path;
    description
        .entries
        .iter()
        .enumerate()
        .filter_map(|(candidate, entry)| entry.path.starts_with(path).then_some(candidate))
        .collect()
}
pub(super) fn move_target(volume: &Path, relative: &OsString, root: &Path) -> Result<PathBuf> {
    let relative = PathBuf::from(relative);
    // The filter supplies a volume-relative path, not a process-relative path
    // or a caller-chosen drive. Reject traversal and prefix injection outright.
    let mut target = volume.to_path_buf();
    if !target.has_root() {
        target.push(Path::new(r"\"));
    }
    for component in relative.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => target.push(name),
            _ => bail!("The native Move target is invalid"),
        }
    }
    ensure!(
        target.is_absolute() && !inside(&target, root.parent().unwrap_or(root)),
        "The native Move target is still inside the clipboard cache"
    );
    Ok(target)
}
pub(super) fn verify_cached_file(
    work: &Work,
    index: usize,
    path: &Path,
    session: &Arc<dyn PasteSession>,
    original_identity: bool,
) -> Result<()> {
    work.check()?;
    let state = &work.root.state;
    let expected = *state
        .identities
        .lock()
        .unwrap()
        .get(&index)
        .context("Unknown native Move entry")?;
    let size = state.file_size(index)?;
    let (_leaf, leaf_identity) = attributes(path)?;
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "The native Move target is not a regular file"
    );
    let mut cached = File::open(path)?;
    let before = identity(&cached)?;
    ensure!(
        before == leaf_identity,
        "The native Move target redirects to a different file"
    );
    ensure!(
        (!original_identity || (before.file == expected.file && before.volume == expected.volume))
            && before.size == size,
        "The native Move cache identity changed; originals were retained"
    );
    let mut pinned = state.source(index, session, &work.cancelled)?;
    let source = &mut pinned.as_mut().unwrap().file;
    source.seek(SeekFrom::Start(0))?;
    let mut left = vec![0u8; BLOCK];
    let mut right = vec![0u8; BLOCK];
    let mut remaining = size;
    while remaining != 0 {
        work.check()?;
        session.wait_unpaused_cancellable(&work.cancelled)?;
        let count = remaining.min(BLOCK as u64) as usize;
        source.read_exact(&mut left[..count])?;
        cached.read_exact(&mut right[..count])?;
        ensure!(
            left[..count] == right[..count],
            "The native Move data changed; originals were retained"
        );
        remaining -= count as u64;
    }
    let mut extra = [0u8];
    ensure!(
        cached.read(&mut extra)? == 0
            && identity(&cached)? == before
            && attributes(path)?.1 == before,
        "The native Move cache changed while verifying; originals were retained"
    );
    ensure!(
        identity(&pinned.as_ref().unwrap().file)? == pinned.as_ref().unwrap().identity,
        "The verified transfer cache changed while verifying the destination"
    );
    Ok(())
}
pub(super) fn verified_branch(
    work: &Work,
    index: usize,
    destination: Option<&Path>,
    session: &Arc<dyn PasteSession>,
    original_identity: bool,
) -> Result<Vec<usize>> {
    let state = &work.root.state;
    let entries = branch(&state.offer.description, index);
    let source_path = &state.offer.description.entries[index].path;
    for child in &entries {
        work.check()?;
        let descriptor = &state.offer.description.entries[*child];
        let path = match destination {
            Some(target) => joined(target, &descriptor.path[source_path.len()..]),
            None => state.path(&work.root, *child),
        };
        // A successful earlier copy+delete removes children before a containing
        // directory's Delete notification. Only that exact receipt can stand
        // in for a missing file; generic deletion never counts as delivery.
        if destination.is_none() && state.moved.lock().unwrap().contains(child) {
            continue;
        }
        let (_, actual) = attributes(&path)?;
        let expected = *state
            .identities
            .lock()
            .unwrap()
            .get(child)
            .context("Unknown native Move entry")?;
        ensure!(
            !original_identity
                || (actual.file == expected.file && actual.volume == expected.volume),
            "The native Move entry identity changed; originals were retained"
        );
        match descriptor.kind {
            DescriptorKind::Directory => {
                ensure!(
                    fs::symlink_metadata(&path)?.is_dir(),
                    "The native Move folder changed"
                );
            }
            DescriptorKind::File { size } => {
                if destination.is_none() {
                    let generation = state.verified.lock().unwrap().get(child).copied();
                    ensure!(
                        generation == Some(actual) && actual.size == size,
                        "The native Move file was not fully delivered; originals were retained"
                    );
                }
                verify_cached_file(work, *child, &path, session, original_identity)?;
            }
        }
    }
    Ok(entries)
}
