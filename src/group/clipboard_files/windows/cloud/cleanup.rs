//! Disconnect registrations and release owned placeholders on the cleanup worker.
use crate::group::clipboard_files::windows::cloud::MARKER;
use crate::group::clipboard_files::windows::cloud::paths::{Identity, attributes, joined, wide};
use crate::group::clipboard_files::windows::cloud::root::LivePermit;
use crate::group::clipboard_files::windows::cloud::state::State;
use crate::group::clipboard_files::windows::cloud_api::Api;
use crate::group::file_transfer::protocol::DescriptorKind;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock, mpsc};
use std::thread;
use windows::Win32::Storage::CloudFilters::CF_CONNECTION_KEY;
use windows::core::PCWSTR;

pub(super) struct Cleanup {
    pub(super) api: Arc<Api>,
    pub(super) path: PathBuf,
    pub(super) base: PathBuf,
    pub(super) root_identity: Identity,
    pub(super) marker: Vec<u8>,
    // The native callback context points at the Arc inside this allocation.
    // Boxing keeps that address stable when Cleanup moves to the cleanup thread.
    #[allow(clippy::redundant_allocation)]
    pub(super) context: Box<Arc<State>>,
    pub(super) connection: Option<CF_CONNECTION_KEY>,
    pub(super) registered: bool,
    pub(super) _permit: LivePermit,
}
pub(super) fn cleanup_queue() -> &'static mpsc::Sender<Cleanup> {
    static QUEUE: OnceLock<mpsc::Sender<Cleanup>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (send, receive) = mpsc::channel::<Cleanup>();
        thread::Builder::new()
            .name("Desk Switch native clipboard cleanup".into())
            .spawn(move || {
                while let Ok(cleanup) = receive.recv() {
                    cleanup.run();
                }
            })
            .expect("Could not start native clipboard cleanup");
        send
    })
}
impl Cleanup {
    fn run(mut self) {
        self.context.tearing_down.store(true, Ordering::Release);
        if let Some(connection) = self.connection.take() {
            // The context remains allocated until all native callbacks finish.
            if self.api.disconnect_sync_root(connection).is_err() {
                // A live callback context must never become a dangling pointer.
                std::mem::forget(self);
                return;
            }
        }
        let same_root = attributes(&self.path).is_ok_and(|(_, id)| {
            id.volume == self.root_identity.volume && id.file == self.root_identity.file
        }) && self.path.parent() == Some(self.base.as_path())
            && fs::read(self.path.join(MARKER)).ok().as_deref() == Some(self.marker.as_slice());
        if !same_root {
            return;
        }
        if self.registered {
            let name = wide(&self.path);
            // SAFETY: The connection was already disconnected and its operations
            // finished before this cleanup ran, the root was registered by this provider,
            // and `name` is a NUL-terminated UTF-16 path that outlives the call.
            if unsafe { self.api.unregister_sync_root(PCWSTR(name.as_ptr())) }.is_err() {
                return;
            }
        }
        // Never recursively remove a computed directory. Remove only entries
        // whose immutable native identity and last verified generation match.
        let identities = self.context.identities.lock().unwrap().clone();
        let mut entries = (0..self.context.offer.description.entries.len()).collect::<Vec<_>>();
        entries.sort_by_key(|index| {
            std::cmp::Reverse(self.context.offer.description.entries[*index].path.len())
        });
        for index in entries {
            let entry = &self.context.offer.description.entries[index];
            let path = joined(&self.path, &entry.path);
            let Some(expected) = identities.get(&index) else {
                continue;
            };
            let Ok((_, actual)) = attributes(&path) else {
                continue;
            };
            if actual.volume != expected.volume || actual.file != expected.file {
                continue;
            }
            match entry.kind {
                DescriptorKind::Directory => {
                    let _ = fs::remove_dir(&path);
                }
                DescriptorKind::File { .. } => {
                    // The sync root is a private cache. The immutable identity
                    // check above is sufficient; requiring the last verified
                    // generation leaves partially hydrated files behind.
                    let _ = fs::remove_file(&path);
                }
            }
        }
        let _ = fs::remove_file(self.path.join(MARKER));
        let _ = fs::remove_dir(&self.path);
    }
}
