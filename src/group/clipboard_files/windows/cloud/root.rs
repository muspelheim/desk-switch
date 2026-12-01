//! Create and register sync roots and materialize owned placeholders.
use crate::group::clipboard_files::provider::RemoteOffer;
use crate::group::clipboard_files::windows::cloud::callbacks::callbacks;
use crate::group::clipboard_files::windows::cloud::cleanup::{Cleanup, cleanup_queue};
use crate::group::clipboard_files::windows::cloud::paths::{
    attributes, clipboard_path, joined, nonce, safe_cache_base, source_identity, wide,
};
use crate::group::clipboard_files::windows::cloud::state::State;
use crate::group::clipboard_files::windows::cloud::{
    DIRECTORY, LIVE_ROOTS, MARKER, NOT_INDEXED, RETIRED_TTL, ROOT_LIMIT,
};
use crate::group::clipboard_files::windows::cloud_api::Api;
use crate::group::file_transfer::protocol::DescriptorKind;
use anyhow::{Context, Result, anyhow, ensure};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fs;
use std::mem::size_of;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use windows::Win32::Storage::CloudFilters::{
    CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION, CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH,
    CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO, CF_CREATE_FLAG_STOP_ON_ERROR, CF_HARDLINK_POLICY_NONE,
    CF_HYDRATION_POLICY, CF_HYDRATION_POLICY_MODIFIER_VALIDATION_REQUIRED,
    CF_HYDRATION_POLICY_PROGRESSIVE, CF_INSYNC_POLICY_NONE,
    CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
    CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC, CF_PLACEHOLDER_CREATE_INFO, CF_POPULATION_POLICY,
    CF_POPULATION_POLICY_ALWAYS_FULL, CF_POPULATION_POLICY_MODIFIER_NONE,
    CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT, CF_SYNC_POLICIES, CF_SYNC_REGISTRATION,
};
use windows::core::{GUID, PCWSTR};

pub(super) struct LivePermit;
impl LivePermit {
    pub(super) fn acquire() -> Result<Self> {
        LIVE_ROOTS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < ROOT_LIMIT).then_some(count + 1)
            })
            .map_err(|_| anyhow!("Too many file clipboard operations are still in use"))?;
        Ok(Self)
    }
}
impl Drop for LivePermit {
    fn drop(&mut self) {
        LIVE_ROOTS.fetch_sub(1, Ordering::AcqRel);
    }
}
pub(super) struct Root {
    pub(super) base: PathBuf,
    pub(super) path: PathBuf,
    pub(super) state: Arc<State>,
    pub(super) retired: Mutex<Option<Instant>>,
    cleanup: Mutex<Option<Cleanup>>,
}

impl Drop for Root {
    fn drop(&mut self) {
        self.state.tearing_down.store(true, Ordering::Release);
        if let Some(cleanup) = self.cleanup.get_mut().unwrap().take() {
            // In particular this must not synchronously disconnect from inside
            // a Cloud Files callback, which would wait for itself to return.
            let _ = cleanup_queue().send(cleanup);
        }
    }
}
impl Root {
    pub(super) fn create(offer: RemoteOffer, base: &Path) -> Result<Arc<Self>> {
        let permit = LivePermit::acquire()?;
        let api =
            Api::new().context("On-demand file paste requires the Windows Cloud Files platform")?;
        let base = safe_cache_base(base)?;
        let token = nonce()?;
        let path = base.join(format!("offer-{}", crate::config::hex(&token)));
        fs::create_dir(&path)?;
        let (_, root_identity) = attributes(&path)?;
        let marker = source_identity(&token, 0);
        fs::write(path.join(MARKER), &marker)?;
        let file_locks = (0..offer.description.entries.len())
            .map(|_| Mutex::new(()))
            .collect();
        let pinned = (0..offer.description.entries.len())
            .map(|_| Mutex::new(None))
            .collect();
        let state = Arc::new(State {
            offer,
            api: api.clone(),
            token,
            owner: Mutex::new(Weak::new()),
            connection: AtomicI64::new(0),
            root_identity,
            identities: Mutex::new(BTreeMap::new()),
            verified: Mutex::new(BTreeMap::new()),
            hydrated: Mutex::new(BTreeMap::new()),
            consumer_reads: Mutex::new(BTreeMap::new()),
            requests: Mutex::new(BTreeMap::new()),
            file_locks,
            pinned,
            opened: Mutex::new(BTreeMap::new()),
            sessions: Mutex::new(BTreeMap::new()),
            explicit: Mutex::new(BTreeMap::new()),
            moves: Mutex::new(BTreeMap::new()),
            moved: Mutex::new(BTreeSet::new()),
            destinations: Mutex::new(BTreeMap::new()),
            accepting: AtomicBool::new(true),
            tearing_down: AtomicBool::new(false),
            busy: AtomicUsize::new(0),
            initialized: AtomicBool::new(false),
            ambiguous: AtomicBool::new(false),
            move_blocked: AtomicBool::new(false),
            move_done: AtomicBool::new(false),
            monitor_running: AtomicBool::new(false),
            native_activity: Mutex::new(Instant::now()),
            #[cfg(test)]
            test_destination: Mutex::new(None),
            move_lock: Mutex::new(()),
        });
        let context = Box::new(state.clone());
        let root = Arc::new(Self {
            base: base.clone(),
            path: path.clone(),
            state: state.clone(),
            retired: Mutex::new(None),
            cleanup: Mutex::new(Some(Cleanup {
                api: api.clone(),
                path: path.clone(),
                base,
                root_identity,
                marker,
                context,
                connection: None,
                registered: false,
                _permit: permit,
            })),
        });
        *state.owner.lock().unwrap() = Arc::downgrade(&root);
        let name = wide(&path);
        let provider = "Desk Switch file clipboard\0"
            .encode_utf16()
            .collect::<Vec<_>>();
        let version = concat!(env!("CARGO_PKG_VERSION"), "\0")
            .encode_utf16()
            .collect::<Vec<_>>();
        let registration = CF_SYNC_REGISTRATION {
            StructSize: size_of::<CF_SYNC_REGISTRATION>() as u32,
            ProviderName: PCWSTR(provider.as_ptr()),
            ProviderVersion: PCWSTR(version.as_ptr()),
            SyncRootIdentity: state.token.as_ptr().cast(),
            SyncRootIdentityLength: state.token.len() as u32,
            ProviderId: GUID::from_u128(0xdba8f38b_7bbd_4a22_91e6_64d679d0488c),
            ..Default::default()
        };
        let policies = CF_SYNC_POLICIES {
            StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
            Hydration: CF_HYDRATION_POLICY {
                Primary: CF_HYDRATION_POLICY_PROGRESSIVE,
                Modifier: CF_HYDRATION_POLICY_MODIFIER_VALIDATION_REQUIRED,
            },
            Population: CF_POPULATION_POLICY {
                Primary: CF_POPULATION_POLICY_ALWAYS_FULL,
                Modifier: CF_POPULATION_POLICY_MODIFIER_NONE,
            },
            InSync: CF_INSYNC_POLICY_NONE,
            HardLink: CF_HARDLINK_POLICY_NONE,
            ..Default::default()
        };
        // SAFETY: `name` is a NUL-terminated UTF-16 path to the directory this
        // function created, and `registration` and `policies` are live structures
        // whose embedded pointers refer to `provider`, `version` and the state token,
        // all of which outlive the call.
        unsafe {
            api.register_sync_root(
                PCWSTR(name.as_ptr()),
                &registration,
                &policies,
                CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT,
            )
        }?;
        root.cleanup.lock().unwrap().as_mut().unwrap().registered = true;
        let callbacks = callbacks();
        let pointer = {
            let cleanup = root.cleanup.lock().unwrap();
            (&*cleanup.as_ref().unwrap().context) as *const Arc<State> as *const c_void
        };
        // SAFETY: `callbacks` is a live registration table terminated by its
        // `CF_CALLBACK_TYPE_NONE` entry, `pointer` addresses the boxed `Arc<State>`
        // whose address stays stable and which outlives the connection, and `name` is
        // a NUL-terminated UTF-16 path.
        let key = unsafe {
            api.connect_sync_root(
                PCWSTR(name.as_ptr()),
                callbacks.as_ptr(),
                pointer,
                CF_CONNECT_FLAG_REQUIRE_PROCESS_INFO
                    | CF_CONNECT_FLAG_REQUIRE_FULL_FILE_PATH
                    | CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION,
            )
        }?;
        state.connection.store(key.0, Ordering::Release);
        root.cleanup.lock().unwrap().as_mut().unwrap().connection = Some(key);
        root.create_placeholders()?;
        state.initialized.store(true, Ordering::Release);
        Ok(root)
    }
    pub(super) fn paths(&self) -> Vec<PathBuf> {
        self.state
            .offer
            .description
            .roots
            .iter()
            .map(|name| clipboard_path(&self.path.join(name)))
            .collect()
    }
    fn create_placeholders(&self) -> Result<()> {
        let mut entries = (0..self.state.offer.description.entries.len()).collect::<Vec<_>>();
        entries.sort_by_key(|index| self.state.offer.description.entries[*index].path.len());
        for index in entries {
            let entry = &self.state.offer.description.entries[index];
            let parent = joined(&self.path, &entry.path[..entry.path.len() - 1]);
            let name = entry
                .path
                .last()
                .unwrap()
                .encode_utf16()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let identity_blob = source_identity(&self.state.token, index);
            let mut placeholder = CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: PCWSTR(name.as_ptr()),
                FileIdentity: identity_blob.as_ptr().cast(),
                FileIdentityLength: identity_blob.len() as u32,
                Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC
                    | CF_PLACEHOLDER_CREATE_FLAG_DISABLE_ON_DEMAND_POPULATION,
                ..Default::default()
            };
            placeholder.FsMetadata.FileSize = match entry.kind {
                DescriptorKind::Directory => 0,
                DescriptorKind::File { size } => size as i64,
            };
            placeholder.FsMetadata.BasicInfo.FileAttributes = match entry.kind {
                DescriptorKind::Directory => DIRECTORY,
                DescriptorKind::File { .. } => 0x20,
            } | NOT_INDEXED;
            let parent_name = wide(&parent);
            // SAFETY: `parent_name` is a NUL-terminated UTF-16 path to a directory
            // inside the registered sync root, and `placeholder` is a live structure whose
            // embedded pointers refer to `name` and `identity_blob`, both of which outlive
            // the call.
            unsafe {
                self.state.api.create_placeholders(
                    PCWSTR(parent_name.as_ptr()),
                    std::slice::from_mut(&mut placeholder),
                    CF_CREATE_FLAG_STOP_ON_ERROR,
                )
            }?;
            let (_, identity) = attributes(&parent.join(entry.path.last().unwrap()))?;
            ensure!(
                identity.volume == self.state.root_identity.volume,
                "The native clipboard cache changed volumes"
            );
            self.state
                .identities
                .lock()
                .unwrap()
                .insert(index, identity);
            if matches!(entry.kind, DescriptorKind::File { size: 0 }) {
                self.state.verified.lock().unwrap().insert(index, identity);
            }
        }
        Ok(())
    }
    pub(super) fn reapable(&self) -> bool {
        let retired = self.retired.lock().unwrap().is_some_and(|at| {
            at.elapsed() >= RETIRED_TTL || self.state.move_done.load(Ordering::Acquire)
        });
        // Each guard ends at its own statement; State::session/release_idle use
        // sessions before opened, so a compound temporary must not invert it.
        let sessions = self.state.sessions.lock().unwrap().is_empty();
        let opened = self.state.opened.lock().unwrap().is_empty();
        retired && self.state.busy.load(Ordering::Acquire) == 0 && opened && sessions
    }
}
