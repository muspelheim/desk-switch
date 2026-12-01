use crate::group::clipboard_files::windows as native;
use crate::group::clipboard_files::windows::cloud::paths::{Identity, attributes, joined};
use crate::group::clipboard_files::windows::cloud::publication::remove_fixture_registrations;
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::clipboard_files::windows::cloud::{LIVE_ROOTS, MARKER, REPARSE};
use crate::group::file_transfer::protocol::{self};
use anyhow::{Context, Result, ensure};
use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const FIXTURE_MARKER: &str = ".desk-switch-cloud-ci-owner";
pub(super) const WAIT: Duration = Duration::from_secs(35);

pub(super) fn require_isolated_ci() {
    assert_eq!(std::env::var("GITHUB_ACTIONS").as_deref(), Ok("true"));
    assert_eq!(
        std::env::var("RUNNER_ENVIRONMENT").as_deref(),
        Ok("github-hosted"),
        "Cloud Files tests must never run on a self-hosted or user desktop"
    );
    assert_eq!(
        std::env::var("DESK_SWITCH_NATIVE_CLIPBOARD_TEST").as_deref(),
        Ok("1"),
        "Cloud Files tests require the explicit disposable-CI opt-in"
    );
}

pub(super) fn wait_for(mut condition: impl FnMut() -> Result<bool>, label: &str) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    loop {
        if condition()? {
            return Ok(());
        }
        ensure!(Instant::now() < deadline, "Timed out waiting for {label}");
        thread::sleep(Duration::from_millis(10));
    }
}

pub(super) fn clipboard_retry<T>(mut action: impl FnMut() -> Result<T>) -> Result<T> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        match action() {
            Ok(value) => return Ok(value),
            Err(error) if Instant::now() >= deadline => return Err(error),
            Err(_) => thread::sleep(Duration::from_millis(10)),
        }
    }
}

pub(super) fn ordinary_dos_path(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}

pub(super) fn check_bound(root: &Path, path: &Path) -> Result<()> {
    let root = ordinary_dos_path(root);
    let path = ordinary_dos_path(path);
    ensure!(
        path.is_absolute()
            && path.starts_with(&root)
            && path
                .components()
                .all(|part| !matches!(part, Component::ParentDir | Component::CurDir)),
        "A native test path escaped its fixture: {}",
        path.display()
    );
    let mut existing = path.as_path();
    while !existing.try_exists()? {
        existing = existing.parent().context("Missing fixture path ancestor")?;
    }
    ensure!(
        ordinary_dos_path(&existing.canonicalize()?).starts_with(&root),
        "A native test path resolves outside its fixture"
    );
    Ok(())
}

pub(super) fn validate_fixture(root: &Path, token: &str) -> Result<()> {
    let temporary = PathBuf::from(
        std::env::var_os("RUNNER_TEMP")
            .context("The hosted runner temporary directory is missing")?,
    )
    .canonicalize()?;
    ensure!(
        root.is_absolute()
            && root.parent() == Some(temporary.as_path())
            && root
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("desk-switch-cloud-ci-"))
            && root.canonicalize()? == root,
        "The native test fixture is not its original temporary directory"
    );
    let metadata = fs::symlink_metadata(root)?;
    ensure!(
        metadata.is_dir() && metadata.file_attributes() & REPARSE == 0,
        "The native test fixture was redirected"
    );
    ensure!(
        fs::read(root.join(FIXTURE_MARKER))? == token.as_bytes(),
        "The native test fixture ownership marker changed"
    );
    Ok(())
}

struct OwnedEntry {
    path: PathBuf,
    id: Identity,
    directory: bool,
}

pub(super) struct Fixture {
    pub(super) root: PathBuf,
    pub(super) token: String,
    owned: Vec<OwnedEntry>,
    sequence: Cell<u64>,
    initial_roots: usize,
    cleaned: bool,
}

impl Fixture {
    pub(super) fn create() -> Result<Self> {
        require_isolated_ci();
        let token = format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()
        );
        let temporary = PathBuf::from(
            std::env::var_os("RUNNER_TEMP")
                .context("The hosted runner temporary directory is missing")?,
        )
        .canonicalize()?;
        let root = temporary.join(format!("desk-switch-cloud-ci-{token}"));
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        fs::write(root.join(FIXTURE_MARKER), token.as_bytes())?;
        let fixture = Self {
            root,
            token,
            owned: Vec::new(),
            sequence: Cell::new(0),
            initial_roots: LIVE_ROOTS.load(Ordering::Acquire),
            cleaned: false,
        };
        validate_fixture(&fixture.root, &fixture.token)?;
        fixture.log("Created isolated native Cloud Files fixture")?;
        eprintln!("Native Cloud Files artifacts: {}", fixture.root.display());
        Ok(fixture)
    }

    pub(super) fn log(&self, message: &str) -> Result<()> {
        validate_fixture(&self.root, &self.token)?;
        let mut log = OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.root.join("cloud-native.log"))?;
        writeln!(log, "{message}")?;
        Ok(())
    }

    pub(super) fn directory(&mut self, relative: &str) -> Result<PathBuf> {
        let path = self.root.join(relative);
        check_bound(&self.root, &path)?;
        fs::create_dir_all(&path)?;
        let mut current = path.as_path();
        while current != self.root {
            self.remember(current)?;
            current = current.parent().context("Invalid fixture directory")?;
        }
        Ok(path)
    }

    pub(super) fn file(&mut self, relative: &str, bytes: &[u8], retain: bool) -> Result<PathBuf> {
        let path = self.root.join(relative);
        let parent = path.parent().context("Missing fixture file parent")?;
        let relative_parent = parent
            .strip_prefix(&self.root)?
            .to_string_lossy()
            .into_owned();
        if !relative_parent.is_empty() {
            self.directory(&relative_parent)?;
        }
        check_bound(&self.root, &path)?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if !retain {
            self.remember(&path)?;
        }
        Ok(path)
    }

    pub(super) fn remember(&mut self, path: &Path) -> Result<()> {
        check_bound(&self.root, path)?;
        if self.owned.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        let (_, id) = attributes(path)?;
        self.owned.push(OwnedEntry {
            path: path.to_path_buf(),
            id,
            directory: fs::symlink_metadata(path)?.is_dir(),
        });
        Ok(())
    }

    pub(super) fn remember_root(&mut self, root: &Root) -> Result<()> {
        self.remember(&root.path)?;
        self.remember(&root.path.join(MARKER))?;
        for entry in &root.state.offer.description.entries {
            self.remember(&joined(&root.path, &entry.path))?;
        }
        Ok(())
    }

    pub(super) fn remember_rejected_roots(
        &mut self,
        base: &Path,
        description: &protocol::Description,
    ) -> Result<()> {
        for entry in fs::read_dir(base)? {
            let path = entry?.path();
            check_bound(&self.root, &path)?;
            ensure!(
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("offer-"))
            );
            if !path.try_exists()? {
                continue;
            }
            self.remember(&path)?;
            for relative in description.entries.iter().map(|entry| &entry.path) {
                let child = joined(&path, relative);
                if child.try_exists()? {
                    self.remember(&child)?;
                }
            }
            let marker = path.join(MARKER);
            if marker.try_exists()? {
                self.remember(&marker)?;
            }
        }
        Ok(())
    }

    pub(super) fn remember_sequence(&self) -> Result<u64> {
        // SAFETY: The call only reads the clipboard serial number; it takes no
        // pointer and needs no open clipboard.
        let sequence = u64::from(unsafe { native::GetClipboardSequenceNumber() });
        ensure!(
            sequence != 0,
            "The isolated clipboard has no sequence number"
        );
        self.sequence.set(sequence);
        Ok(sequence)
    }

    pub(super) fn clean(&mut self) -> Result<()> {
        if self.cleaned {
            return Ok(());
        }
        validate_fixture(&self.root, &self.token)?;
        let expected = self.sequence.get();
        if expected != 0 {
            clipboard_retry(|| {
                native::OWNER.with(|slot| -> Result<()> {
                    let slot = slot.borrow();
                    let Some(owner) = slot.as_ref() else {
                        return Ok(());
                    };
                    let _clipboard = native::Clipboard::open(owner.0)?;
                    // SAFETY: The call only reads the current clipboard owner window handle
                    // and compares it with the fixture's own owner window; it takes
                    // no pointer and needs no open clipboard.
                    if unsafe { native::GetClipboardOwner() } == owner.0
                        // SAFETY: The call only reads the clipboard serial number, which must
                        // still equal the serial this fixture published; it takes no pointer and
                        // needs no open clipboard.
                        && u64::from(unsafe { native::GetClipboardSequenceNumber() }) == expected
                    {
                        ensure!(
                            // SAFETY: The clipboard is open on this thread for the whole call, because
                            // the `Clipboard` guard above holds it open for this thread, and the
                            // owner and serial checks above prove that this fixture's own window
                            // still owns this exact clipboard content; emptying it therefore
                            // discards only this test's own data.
                            unsafe { native::EmptyClipboard() } != 0,
                            "Could not release fixture clipboard"
                        );
                    }
                    Ok(())
                })
            })?;
        }
        remove_fixture_registrations(&self.root);
        wait_for(
            || Ok(LIVE_ROOTS.load(Ordering::Acquire) <= self.initial_roots),
            "owned Cloud Files connections to disconnect",
        )?;
        self.owned
            .sort_by_key(|entry| std::cmp::Reverse(entry.path.components().count()));
        for entry in &self.owned {
            if !entry.path.try_exists()? {
                continue;
            }
            check_bound(&self.root, &entry.path)?;
            let (_, actual) = attributes(&entry.path)?;
            ensure!(
                actual.volume == entry.id.volume && actual.file == entry.id.file,
                "Refusing to remove a replaced fixture entry: {}",
                entry.path.display()
            );
            if entry.directory {
                // A directory containing retained source fixtures or logs is
                // deliberately left in place; never recursively remove it.
                match fs::remove_dir(&entry.path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::DirectoryNotEmpty => {}
                    Err(error) => return Err(error.into()),
                }
            } else {
                fs::remove_file(&entry.path)?;
            }
        }
        self.log("Disconnected owned roots; removed only recorded identities; retained Copy/cancel originals, source journals, and logs")?;
        self.cleaned = true;
        Ok(())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = self.clean() {
            eprintln!("Native Cloud Files fixture cleanup retained entries: {error:#}");
            let _ = self.log(&format!("Cleanup retained entries: {error:#}"));
        }
    }
}
