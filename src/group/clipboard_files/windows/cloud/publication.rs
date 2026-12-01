//! Publish the native clipboard selection and retain active registrations.
use crate::group::clipboard_files::provider::{PublishedOffer, RemoteOffer};
use crate::group::clipboard_files::windows::cloud::paths::{inside, normalized};
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::{Clipboard, publish_paths, read_locked};
use crate::group::file_transfer::protocol::Operation;
use anyhow::{Context, Result};
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Default)]
struct Registry {
    roots: Vec<Arc<Root>>,
    bases: BTreeSet<PathBuf>,
}
thread_local! {
    static ROOTS: RefCell<Registry> = RefCell::new(Registry::default());
}

#[cfg(test)]
pub(super) fn remove_fixture_registrations(fixture: &Path) {
    ROOTS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry
            .roots
            .retain(|root| !root.path.starts_with(fixture));
        registry.bases.retain(|base| !base.starts_with(fixture));
    });
}

#[cfg(test)]
pub(super) fn registered_root(offer_id: &str) -> Option<Arc<Root>> {
    ROOTS.with(|registry| {
        registry
            .borrow()
            .roots
            .iter()
            .find(|root| root.state.offer.id == offer_id)
            .cloned()
    })
}

#[cfg(test)]
pub(super) fn release_registered_root(root: &Arc<Root>) {
    ROOTS.with(|registry| {
        registry
            .borrow_mut()
            .roots
            .retain(|registered| !Arc::ptr_eq(registered, root));
    });
}

pub(in crate::group::clipboard_files::windows) fn owns_paths(paths: &[PathBuf]) -> bool {
    ROOTS.with(|registry| {
        let registry = registry.borrow();
        !paths.is_empty()
            && paths
                .iter()
                .any(|path| registry.bases.iter().any(|base| inside(path, base)))
    })
}
pub(in crate::group::clipboard_files::windows) fn owns_path(path: &Path) -> bool {
    ROOTS.with(|registry| {
        registry
            .borrow()
            .bases
            .iter()
            .any(|base| inside(path, base))
    })
}
pub(in crate::group::clipboard_files::windows) fn publish(
    offer: RemoteOffer,
    expected: u64,
) -> Result<Option<Box<dyn PublishedOffer>>> {
    let base = dirs::cache_dir()
        .context("The local cache directory is unavailable")?
        .join("Desk Switch")
        .join("File clipboard");
    publish_at(offer, expected, &base)
}
pub(super) fn publish_at(
    offer: RemoteOffer,
    expected: u64,
    base: &Path,
) -> Result<Option<Box<dyn PublishedOffer>>> {
    offer.description.validate()?;
    ROOTS.with(|registry| {
        registry.borrow_mut().roots.retain(|root| !root.reapable());
    });
    let root = Root::create(offer, base)?;
    let paths = root.paths();
    let Some(receipt) = publish_paths(&paths, Some(expected), root.state.offer.operation)? else {
        return Ok(None);
    };
    ROOTS.with(|registry| {
        let mut registry = registry.borrow_mut();
        registry.bases.insert(root.base.clone());
        registry.roots.push(root.clone());
    });
    Ok(Some(Box::new(Binding {
        root,
        sequence: AtomicU64::new(receipt.sequence),
    })))
}
struct Binding {
    root: Arc<Root>,
    sequence: AtomicU64,
}
impl PublishedOffer for Binding {
    fn is_current(&self) -> Result<bool> {
        let clipboard = Clipboard::open(ptr::null_mut())?;
        let Some(selection) = read_locked(&clipboard, false)? else {
            return Ok(false);
        };
        let matches = same_selection(
            &self.root.paths(),
            self.root.state.offer.operation,
            &selection.paths,
            selection.operation,
        );
        if matches {
            self.sequence.store(selection.sequence, Ordering::Release);
        }
        Ok(matches)
    }
    fn sequence(&self) -> Option<u64> {
        Some(self.sequence.load(Ordering::Acquire))
    }
    fn local_paths(&self) -> Vec<PathBuf> {
        self.root.paths()
    }
}
pub(super) fn same_selection(
    expected: &[PathBuf],
    operation: Operation,
    actual: &[PathBuf],
    actual_operation: Operation,
) -> bool {
    operation == actual_operation
        && expected.len() == actual.len()
        && expected
            .iter()
            .zip(actual)
            .all(|(expected, actual)| normalized(expected) == normalized(actual))
}
impl Drop for Binding {
    fn drop(&mut self) {
        *self.root.retired.lock().unwrap() = Some(Instant::now());
        self.root.state.accepting.store(false, Ordering::Release);
    }
}
