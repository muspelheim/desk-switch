use super::actor::ActorFile;
use super::fixture::{Fixture, WAIT, check_bound};
use crate::group::clipboard_files::provider::{
    DemandProvider, NativeResult, PasteIntent, PasteSession, RemoteOffer,
};
use crate::group::clipboard_files::windows::cloud::BLOCK;
use crate::group::clipboard_files::windows::cloud::paths::{
    Identity, attributes, identity, joined,
};
use crate::group::file_transfer::hosted_source_move as source_move;
use crate::group::file_transfer::protocol::{self, DescriptorKind, Operation};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Source {
    path: PathBuf,
    id: Identity,
    digest: [u8; 32],
    size: u64,
}

pub(super) struct SourceAuthority {
    selection: source_move::SourceSelection,
    cut_roots: String,
    pub(super) manifest: Option<protocol::Manifest>,
    pub(super) state: PathBuf,
    originals: Vec<PathBuf>,
}

pub(super) struct Mock {
    root: PathBuf,
    sources: BTreeMap<usize, Source>,
    pub(super) source_authority: Mutex<Option<SourceAuthority>>,
    pub(super) begins: AtomicUsize,
    pub(super) leases: AtomicUsize,
    pub(super) retired: AtomicBool,
    pub(super) terminal: AtomicBool,
    pub(super) paused: Mutex<bool>,
    changed: Condvar,
    pub(super) waiting: AtomicUsize,
    pub(super) intents: Mutex<Vec<PasteIntent>>,
    pub(super) reads: Mutex<Vec<(usize, u64, usize)>>,
    pub(super) results: Mutex<Vec<NativeResult>>,
}

impl Mock {
    fn check_live(&self) -> Result<()> {
        ensure!(
            !self.terminal.load(Ordering::Acquire),
            "The fixture paste was cancelled"
        );
        Ok(())
    }

    pub(super) fn release(&self) {
        *self.paused.lock().unwrap() = false;
        self.changed.notify_all();
    }

    fn wait_gate(&self, cancel: &AtomicBool) -> Result<()> {
        struct Waiting<'a>(&'a AtomicUsize);
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::AcqRel);
            }
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let _waiting = Waiting(&self.waiting);
        let mut paused = self.paused.lock().unwrap();
        let deadline = Instant::now() + WAIT;
        loop {
            ensure!(
                !cancel.load(Ordering::Acquire),
                "The native fixture range was cancelled"
            );
            self.check_live()?;
            if !*paused {
                return Ok(());
            }
            ensure!(Instant::now() < deadline, "The mock read gate timed out");
            // Native CancelFetch changes its AtomicBool without owning this
            // mock's Condvar. A short bounded wait must still notice it.
            paused = self
                .changed
                .wait_timeout(paused, Duration::from_millis(20))
                .unwrap()
                .0;
        }
    }

    pub(super) fn verify_originals(&self) -> Result<()> {
        for source in self.sources.values() {
            check_bound(&self.root, &source.path)?;
            let (_, actual) = attributes(&source.path)?;
            ensure!(
                actual == source.id,
                "A mock original changed or was deleted"
            );
            ensure!(<[u8; 32]>::from(Sha256::digest(fs::read(&source.path)?)) == source.digest);
        }
        Ok(())
    }

    fn prepare_move_manifest(&self) -> Result<()> {
        let mut authority = self.source_authority.lock().unwrap();
        let Some(authority) = authority.as_mut() else {
            return Ok(());
        };
        if authority.manifest.is_some() {
            return Ok(());
        }
        let cancel = AtomicBool::new(false);
        let export = authority.selection.prepare(
            &authority.state,
            &"44".repeat(16),
            protocol::MAX_TOTAL,
            &cancel,
            |_| {},
        )?;
        ensure!(export.manifest.description() == authority.selection.description);
        for (index, entry) in export.manifest.entries.iter().enumerate() {
            if let protocol::Kind::File { size, sha256 } = &entry.kind {
                let source = self
                    .sources
                    .get(&index)
                    .context("The bound manifest index changed")?;
                ensure!(
                    *size == source.size && *sha256 == crate::config::hex(&source.digest),
                    "The source cleanup manifest differs from provider bytes"
                );
            }
        }
        authority.manifest = Some(export.manifest.clone());
        Ok(())
    }

    pub(super) fn finalize_sources(&self, fixture: &Fixture) -> Result<()> {
        ensure!(
            self.results
                .lock()
                .unwrap()
                .iter()
                .any(|result| matches!(result, NativeResult::MoveCommitted { .. })),
            "Source cleanup requires a real full-batch native receipt"
        );
        self.verify_originals()?;
        let SourceAuthority {
            selection,
            cut_roots,
            manifest,
            state,
            originals,
        } = self
            .source_authority
            .lock()
            .unwrap()
            .take()
            .context("No captured source Cut authority")?;
        let manifest = manifest.context("Native demand did not prepare a bound source manifest")?;
        let binding = source_move::SourceMoveBinding {
            workspace: "hosted-native-fixture".into(),
            peer: "11".repeat(32),
            offer: "22".repeat(16),
            paste: "33".repeat(16),
            export: manifest.id.clone(),
            manifest_digest: manifest.digest()?,
            cut_grant: "55".repeat(16),
            cut_roots,
        };
        let outcome = source_move::with_hosted_native_trash(&fixture.root, || {
            selection.finalize_move(&state, &manifest, &binding)
        })??;
        ensure!(
            outcome.state == source_move::SourceMoveState::Moved,
            "The native source cleanup did not reach Moved: {outcome:?}"
        );
        ensure!(outcome.locations.len() == originals.len());
        for original in &originals {
            check_bound(&fixture.root, original)?;
            ensure!(
                !original.try_exists()?,
                "A committed source original was not recycled"
            );
        }
        for location in &outcome.locations {
            let item = location
                .recovery
                .as_ref()
                .context("A moved source lacks a Recycle Bin receipt")?;
            ensure!(
                item.try_exists()?,
                "The native Recycle Bin receipt item is missing"
            );
            for source in self.sources.values() {
                let Ok(relative) = source.path.strip_prefix(&location.original) else {
                    continue;
                };
                let recycled = if relative.as_os_str().is_empty() {
                    item.clone()
                } else {
                    item.join(relative)
                };
                let bytes = fs::read(&recycled)?;
                ensure!(
                    bytes.len() as u64 == source.size
                        && <[u8; 32]>::from(Sha256::digest(&bytes)) == source.digest,
                    "The native Recycle Bin receipt bytes differ from the verified source"
                );
            }
        }
        fixture.log(&format!(
            "Real source cleanup after native Move: {}",
            serde_json::to_string(&outcome)?
        ))?;
        Ok(())
    }

    pub(super) fn assert_committed(&self, entries: usize, consumer: u32) -> Result<bool> {
        let results = self.results.lock().unwrap();
        let commits = results
            .iter()
            .filter_map(|result| {
                if let NativeResult::MoveCommitted { consumer, entries } = result {
                    Some((consumer, entries))
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        ensure!(
            commits.len() <= 1,
            "The native Move was committed more than once"
        );
        if let Some((receipt, actual)) = commits.first() {
            ensure!(receipt.process_id == consumer && receipt.started != 0);
            ensure!(
                actual.as_slice() == (0..entries).collect::<Vec<_>>().as_slice(),
                "The Move receipt omitted part of its batch"
            );
            return Ok(true);
        }
        for result in results.iter() {
            if let NativeResult::Failed(message) = result {
                bail!("The fixture native Move failed: {message}");
            }
        }
        Ok(false)
    }
}

struct MockProvider {
    shared: Arc<Mock>,
    pinned: bool,
}

impl DemandProvider for MockProvider {
    fn lease(&self) -> Result<Arc<dyn DemandProvider>> {
        ensure!(
            self.pinned || !self.shared.retired.load(Ordering::Acquire),
            "The fixture offer was retired"
        );
        self.shared.leases.fetch_add(1, Ordering::AcqRel);
        Ok(Arc::new(Self {
            shared: self.shared.clone(),
            pinned: true,
        }))
    }

    fn begin(&self, intent: PasteIntent) -> Result<Arc<dyn PasteSession>> {
        ensure!(
            self.pinned || !self.shared.retired.load(Ordering::Acquire),
            "An unleased retired fixture was started"
        );
        self.shared.check_live()?;
        self.shared.begins.fetch_add(1, Ordering::AcqRel);
        self.shared.intents.lock().unwrap().push(intent);
        // Preparing the real source manifest is demand-only. Metadata capture
        // before publication did not read or spool any source file contents.
        self.shared.prepare_move_manifest()?;
        Ok(Arc::new(MockSession {
            shared: self.shared.clone(),
        }))
    }
}

struct MockSession {
    shared: Arc<Mock>,
}

impl PasteSession for MockSession {
    fn id(&self) -> &str {
        "isolated-ci-verified-session"
    }

    fn open_verified(&self, index: usize) -> Result<File> {
        self.open_verified_cancellable(index, &AtomicBool::new(false))
    }

    fn open_verified_cancellable(&self, index: usize, cancel: &AtomicBool) -> Result<File> {
        self.shared.wait_gate(cancel)?;
        self.shared.check_live()?;
        let source = self
            .shared
            .sources
            .get(&index)
            .context("The mock entry is not a file")?;
        check_bound(&self.shared.root, &source.path)?;
        let mut file = File::open(&source.path)?;
        ensure!(
            identity(&file)? == source.id,
            "The mock verified storage identity changed"
        );
        let mut bytes = Vec::new();
        let mut block = [0u8; 8192];
        loop {
            ensure!(
                !cancel.load(Ordering::Acquire),
                "The native fixture range was cancelled"
            );
            let count = file.read(&mut block)?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&block[..count]);
        }
        ensure!(
            bytes.len() as u64 == source.size
                && <[u8; 32]>::from(Sha256::digest(&bytes)) == source.digest,
            "The mock verified storage digest changed"
        );
        ensure!(identity(&file)? == source.id);
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    }

    fn wait_verified(&self) -> Result<()> {
        self.shared.check_live()
    }

    fn wait_verified_cancellable(&self, cancel: &AtomicBool) -> Result<()> {
        self.shared.wait_gate(cancel)
    }

    fn wait_unpaused(&self) -> Result<()> {
        self.shared.wait_gate(&AtomicBool::new(false))
    }

    fn wait_unpaused_cancellable(&self, cancel: &AtomicBool) -> Result<()> {
        self.shared.wait_gate(cancel)
    }

    fn report_read(&self, index: usize, offset: u64, count: usize) -> Result<()> {
        self.shared.check_live()?;
        let source = self
            .shared
            .sources
            .get(&index)
            .context("Unknown mock source")?;
        ensure!(
            count != 0
                && offset
                    .checked_add(count as u64)
                    .is_some_and(|end| end <= source.size)
        );
        self.shared
            .reads
            .lock()
            .unwrap()
            .push((index, offset, count));
        Ok(())
    }

    fn is_terminal(&self) -> bool {
        self.shared.terminal.load(Ordering::Acquire)
    }

    fn can_retry_move(&self) -> bool {
        !self
            .shared
            .results
            .lock()
            .unwrap()
            .iter()
            .any(|result| matches!(result, NativeResult::MoveCommitted { .. }))
    }

    fn native_complete(&self, result: NativeResult) -> Result<()> {
        let terminal = matches!(
            result,
            NativeResult::MoveCommitted { .. } | NativeResult::Cancelled | NativeResult::Failed(_)
        );
        self.shared.results.lock().unwrap().push(result);
        if terminal {
            self.shared.terminal.store(true, Ordering::Release);
        }
        self.shared.changed.notify_all();
        Ok(())
    }
}

pub(super) enum Shape {
    File,
    Tree,
    Pair,
}

pub(super) fn make_offer(
    fixture: &mut Fixture,
    name: &str,
    operation: Operation,
    shape: Shape,
    paused: bool,
) -> Result<(RemoteOffer, Arc<Mock>, Vec<ActorFile>)> {
    let specs: Vec<(Vec<&str>, Option<usize>)> = match shape {
        Shape::File => vec![(vec!["paste file.bin"], Some(BLOCK + 123))],
        Shape::Pair => vec![
            (vec!["first.bin"], Some(BLOCK + 123)),
            (vec!["second.bin"], Some(BLOCK / 2 + 31)),
        ],
        Shape::Tree => vec![
            (vec!["Cut Folder"], None),
            (vec!["Cut Folder", "first file.bin"], Some(BLOCK + 123)),
            (vec!["Cut Folder", "empty folder"], None),
            (vec!["Cut Folder", "nested"], None),
            (
                vec!["Cut Folder", "nested", "second — пример.txt"],
                Some(9137),
            ),
            (vec!["Cut Folder", "zero.txt"], Some(0)),
        ],
    };
    let original_base = fixture.directory(&format!("sources/{name}"))?;
    let mut root_names = Vec::new();
    let mut created = BTreeMap::new();
    for (index, (components, size)) in specs.into_iter().enumerate() {
        let path = components
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if path.len() == 1 {
            root_names.push(path[0].clone());
        }
        let relative = joined(&PathBuf::from("sources").join(name), &path);
        if let Some(size) = size {
            let bytes = (0..size)
                .map(|offset| ((offset * 37 + index * 53 + name.len()) % 251) as u8)
                .collect::<Vec<_>>();
            let digest = Sha256::digest(&bytes).into();
            // Reads and the mock receipt recorder never remove originals. The
            // successful-Move test separately invokes real, bound source cleanup.
            let source = fixture.file(&relative.to_string_lossy(), &bytes, true)?;
            let (_, id) = attributes(&source)?;
            created.insert(
                path,
                Source {
                    path: source,
                    id,
                    digest,
                    size: size as u64,
                },
            );
        } else {
            fixture.directory(&relative.to_string_lossy())?;
        }
    }
    let originals = root_names
        .iter()
        .map(|name| original_base.join(name))
        .collect::<Vec<_>>();
    let selection = source_move::SourceSelection::capture(&originals, &AtomicBool::new(false))?;
    let description = selection.description.clone();
    let mut sources = BTreeMap::new();
    let mut files = Vec::new();
    for (index, entry) in description.entries.iter().enumerate() {
        if let DescriptorKind::File { size } = entry.kind {
            let source = created
                .remove(&entry.path)
                .context("Source metadata changed its selected path")?;
            ensure!(source.size == size);
            files.push(ActorFile {
                path: entry.path.clone(),
                size,
                digest: source.digest,
            });
            sources.insert(index, source);
        }
    }
    ensure!(created.is_empty());
    let source_authority = if operation == Operation::Move {
        let cut_roots = selection.cut_root_digest()?;
        Some(SourceAuthority {
            selection,
            cut_roots,
            manifest: None,
            state: fixture.root.join(format!("source-state-{name}")),
            originals,
        })
    } else {
        None
    };
    let shared = Arc::new(Mock {
        root: fixture.root.clone(),
        sources,
        source_authority: Mutex::new(source_authority),
        begins: AtomicUsize::new(0),
        leases: AtomicUsize::new(0),
        retired: AtomicBool::new(false),
        terminal: AtomicBool::new(false),
        paused: Mutex::new(paused),
        changed: Condvar::new(),
        waiting: AtomicUsize::new(0),
        intents: Mutex::new(Vec::new()),
        reads: Mutex::new(Vec::new()),
        results: Mutex::new(Vec::new()),
    });
    let offer = RemoteOffer {
        id: format!("isolated-ci-{name}"),
        description,
        operation,
        provider: Arc::new(MockProvider {
            shared: shared.clone(),
            pinned: false,
        }),
    };
    offer.description.validate()?;
    Ok((offer, shared, files))
}
