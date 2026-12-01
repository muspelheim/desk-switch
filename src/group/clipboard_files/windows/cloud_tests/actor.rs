use super::fixture::{Fixture, check_bound, require_isolated_ci, validate_fixture, wait_for};
use crate::group::clipboard_files::windows::cloud::paths::joined;
use crate::group::clipboard_files::windows::cloud::root::Root;
use crate::group::file_transfer::protocol::DescriptorKind;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const CONSUMER_TEST: &str =
    "group::clipboard_files::windows::cloud::native_tests::isolated_ci_cloud_file_consumer";
const PLAN_ENV: &str = "DESK_SWITCH_CLOUD_ACTOR_PLAN";

const EVENTS: [&str; 10] = [
    "ready",
    "go",
    "done",
    "finish",
    "first-deleted",
    "delete-rest",
    "provider-removed",
    "target-reread",
    "delete-denied",
    "delete-finished",
];

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ActorFile {
    pub(super) path: Vec<String>,
    pub(super) size: u64,
    pub(super) digest: [u8; 32],
}

#[derive(Serialize, Deserialize)]
pub(super) struct ActorPlan {
    root: PathBuf,
    token: String,
    mode: String,
    source_base: PathBuf,
    pub(super) selected: Vec<PathBuf>,
    pub(super) destination: PathBuf,
    pub(super) control: PathBuf,
    pub(super) files: Vec<ActorFile>,
    pub(super) directories: Vec<Vec<String>>,
}

pub(super) fn event_path(control: &Path, name: &str) -> Result<PathBuf> {
    ensure!(EVENTS.contains(&name), "Unknown native actor event");
    Ok(control.join(name))
}

pub(super) fn signal(root: &Path, control: &Path, name: &str) -> Result<()> {
    let path = event_path(control, name)?;
    check_bound(root, &path)?;
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    file.write_all(b"isolated native test event\n")?;
    Ok(())
}

pub(super) struct Actor {
    pub(super) child: Child,
    root: PathBuf,
    control: PathBuf,
    logs: PathBuf,
}

impl Actor {
    pub(super) fn spawn(fixture: &Fixture, plan: &ActorPlan) -> Result<Self> {
        validate_fixture(&fixture.root, &fixture.token)?;
        let logs = fixture.root.join(format!("consumer-{}", plan.mode));
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(logs.with_extension("stdout.log"))?;
        let errors = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(logs.with_extension("stderr.log"))?;
        let child = Command::new(std::env::current_exe()?)
            .args([
                "--ignored",
                "--exact",
                CONSUMER_TEST,
                "--nocapture",
                "--test-threads=1",
            ])
            .env(PLAN_ENV, serde_json::to_string(plan)?)
            .stdout(Stdio::from(output))
            .stderr(Stdio::from(errors))
            .spawn()?;
        Ok(Self {
            child,
            root: fixture.root.clone(),
            control: plan.control.clone(),
            logs,
        })
    }

    pub(super) fn wait_event(&mut self, event: &str) -> Result<()> {
        let path = event_path(&self.control, event)?;
        check_bound(&self.root, &path)?;
        let logs = self.logs.clone();
        wait_for(
            || {
                if path.try_exists()? {
                    return Ok(true);
                }
                if let Some(status) = self.child.try_wait()? {
                    bail!(
                        "Native consumer exited before {event}: {status}; logs: {}",
                        logs.display()
                    );
                }
                Ok(false)
            },
            event,
        )
    }

    pub(super) fn signal(&self, event: &str) -> Result<()> {
        signal(&self.root, &self.control, event)
    }

    pub(super) fn finish(mut self, fixture: &mut Fixture) -> Result<()> {
        self.signal("finish")?;
        wait_for(
            || {
                let Some(status) = self.child.try_wait()? else {
                    return Ok(false);
                };
                ensure!(
                    status.success(),
                    "Native consumer failed: {status}; logs: {}",
                    self.logs.display()
                );
                Ok(true)
            },
            "native consumer exit",
        )?;
        for event in EVENTS {
            let path = event_path(&self.control, event)?;
            if path.try_exists()? {
                fixture.remember(&path)?;
            }
        }
        Ok(())
    }

    pub(super) fn abort_pending_read(mut self, fixture: &mut Fixture) -> Result<()> {
        self.child.kill()?;
        wait_for(
            || Ok(self.child.try_wait()?.is_some()),
            "the cancelled native consumer to exit",
        )?;
        for event in EVENTS {
            let path = event_path(&self.control, event)?;
            if path.try_exists()? {
                fixture.remember(&path)?;
            }
        }
        Ok(())
    }
}

impl Drop for Actor {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

pub(super) fn actor_plan(
    fixture: &mut Fixture,
    mode: &str,
    root: &Root,
    files: Vec<ActorFile>,
) -> Result<ActorPlan> {
    let control = fixture.directory(&format!("controls/{mode}"))?;
    let destination_parent = fixture.directory(&format!("destinations/{mode}"))?;
    let destination = if mode == "rename-tree" {
        destination_parent.join("Committed Folder")
    } else {
        destination_parent
    };
    check_bound(&fixture.root, &destination)?;
    Ok(ActorPlan {
        root: fixture.root.clone(),
        token: fixture.token.clone(),
        mode: mode.to_owned(),
        source_base: root.path.clone(),
        selected: root.paths(),
        destination,
        control,
        files,
        directories: root
            .state
            .offer
            .description
            .entries
            .iter()
            .filter_map(|entry| {
                matches!(entry.kind, DescriptorKind::Directory).then_some(entry.path.clone())
            })
            .collect(),
    })
}

pub(super) fn verify_actor_bytes(path: &Path, expected: &ActorFile) -> Result<()> {
    let bytes = fs::read(path)?;
    ensure!(
        bytes.len() as u64 == expected.size
            && <[u8; 32]>::from(Sha256::digest(&bytes)) == expected.digest,
        "Native destination bytes differ: {}",
        path.display()
    );
    Ok(())
}

pub(super) fn verify_move_destination(plan: &ActorPlan) -> Result<()> {
    for file in &plan.files {
        let path = if plan.mode == "rename-tree" {
            joined(&plan.destination, &file.path[1..])
        } else {
            plan.destination
                .join(file.path.last().context("Missing native file name")?)
        };
        check_bound(&plan.root, &path)?;
        verify_actor_bytes(&path, file)?;
    }
    Ok(())
}

pub(super) fn consume() -> Result<()> {
    // This guard also protects direct/accidental execution of the actor test.
    require_isolated_ci();
    let plan: ActorPlan = serde_json::from_str(
        &std::env::var(PLAN_ENV)
            .context("The parent native fixture did not supply an actor plan")?,
    )?;
    validate_fixture(&plan.root, &plan.token)?;
    ensure!(matches!(
        plan.mode.as_str(),
        "retired-read"
            | "cancel-read"
            | "native-cancel"
            | "native-retry"
            | "partial-delete"
            | "rename-tree"
            | "copy-delete"
    ));
    ensure!(!plan.selected.is_empty() && !plan.files.is_empty());
    for path in plan
        .selected
        .iter()
        .chain([&plan.source_base, &plan.destination, &plan.control])
    {
        check_bound(&plan.root, path)?;
    }
    for file in &plan.files {
        let path = joined(&plan.source_base, &file.path);
        check_bound(&plan.root, &path)?;
        ensure!(fs::symlink_metadata(&path)?.len() == file.size);
    }
    for components in &plan.directories {
        let path = joined(&plan.source_base, components);
        check_bound(&plan.root, &path)?;
        ensure!(fs::symlink_metadata(&path)?.is_dir());
        let _ = fs::read_dir(&path)?.collect::<std::io::Result<Vec<_>>>()?;
    }

    // Open carries no byte demand. Keep the handle alive across the parent's
    // clipboard replacement and binding retirement, then read from that handle.
    let mut held = if matches!(
        plan.mode.as_str(),
        "retired-read" | "cancel-read" | "native-cancel" | "native-retry" | "partial-delete"
    ) {
        Some(File::open(&plan.selected[0])?)
    } else {
        None
    };
    if let Some(file) = held.as_mut() {
        // Zero-length and EOF reads are metadata-only probes. Reset the same
        // native handle before the parent permits any actual byte read.
        ensure!(file.read(&mut [])? == 0);
        file.seek(SeekFrom::End(0))?;
        ensure!(file.read(&mut [0u8; 1])? == 0);
        file.seek(SeekFrom::Start(0))?;
    }
    signal(&plan.root, &plan.control, "ready")?;
    wait_for(
        || {
            event_path(&plan.control, "go")?
                .try_exists()
                .map_err(Into::into)
        },
        "the parent to permit actual native I/O",
    )?;
    match plan.mode.as_str() {
        "retired-read" | "cancel-read" | "native-cancel" | "native-retry" => {
            let mut bytes = Vec::new();
            let result = held
                .as_mut()
                .context("Missing pinned native handle")?
                .read_to_end(&mut bytes);
            if plan.mode == "cancel-read" {
                ensure!(
                    result.is_err(),
                    "A cancelled provider exposed native file contents"
                );
            } else {
                result?;
                let expected = &plan.files[0];
                ensure!(
                    bytes.len() as u64 == expected.size
                        && <[u8; 32]>::from(Sha256::digest(&bytes)) == expected.digest
                );
                let copied = plan.destination.join("copied.bin");
                check_bound(&plan.root, &copied)?;
                ensure!(!copied.try_exists()?);
                fs::copy(&plan.selected[0], &copied)?;
                verify_actor_bytes(&copied, expected)?;
                let transient = plan.destination.join("owned-delete-probe.bin");
                check_bound(&plan.root, &transient)?;
                ensure!(!transient.try_exists()?);
                fs::copy(&copied, &transient)?;
                fs::remove_file(&transient)?;
            }
        }
        "partial-delete" => {
            let mut one = [0u8; 1];
            held.as_mut()
                .context("Missing one-byte native reader")?
                .read_exact(&mut one)?;
            check_bound(&plan.root, &plan.selected[0])?;
            let event = if fs::remove_file(&plan.selected[0]).is_err() {
                "delete-denied"
            } else {
                "delete-finished"
            };
            signal(&plan.root, &plan.control, event)?;
        }
        "rename-tree" => {
            ensure!(plan.selected.len() == 1 && !plan.destination.try_exists()?);
            // This is intentionally the first content-affecting operation on
            // the offered tree: same-volume Move may never issue ReadFile first.
            check_bound(&plan.root, &plan.selected[0])?;
            check_bound(&plan.root, &plan.destination)?;
            fs::rename(&plan.selected[0], &plan.destination)?;
            check_bound(&plan.root, &plan.destination)?;
            for file in &plan.files {
                let path = joined(&plan.destination, &file.path[1..]);
                check_bound(&plan.root, &path)?;
                verify_actor_bytes(&path, file)?;
            }
            for components in &plan.directories {
                ensure!(joined(&plan.destination, &components[1..]).is_dir());
            }
        }
        "copy-delete" => {
            ensure!(plan.selected.len() == 2 && plan.files.len() == 2);
            // Reproduce the filesystem operations of a cross-volume Move while
            // retaining the same disposable volume for predictable CI setup.
            for file in &plan.files {
                let source = joined(&plan.source_base, &file.path);
                let target = plan
                    .destination
                    .join(file.path.last().context("Missing selected file name")?);
                check_bound(&plan.root, &source)?;
                check_bound(&plan.root, &target)?;
                ensure!(!target.try_exists()?);
                fs::copy(&source, &target)?;
                verify_actor_bytes(&target, file)?;
            }
            check_bound(&plan.root, &plan.selected[0])?;
            fs::remove_file(&plan.selected[0])?;
            signal(&plan.root, &plan.control, "first-deleted")?;
            wait_for(
                || {
                    event_path(&plan.control, "delete-rest")?
                        .try_exists()
                        .map_err(Into::into)
                },
                "the parent to verify a partial Move is uncommitted",
            )?;
            check_bound(&plan.root, &plan.selected[1])?;
            fs::remove_file(&plan.selected[1])?;
        }
        _ => unreachable!(),
    }
    signal(&plan.root, &plan.control, "done")?;
    if matches!(plan.mode.as_str(), "rename-tree" | "copy-delete") {
        wait_for(
            || Ok(event_path(&plan.control, "provider-removed")?.try_exists()?),
            "the parent to remove the Cloud Files provider",
        )?;
        verify_move_destination(&plan)?;
        signal(&plan.root, &plan.control, "target-reread")?;
    }
    // Stay identifiable until completion callbacks have been authenticated and
    // observed by the parent, rather than exiting immediately after the I/O.
    wait_for(
        || {
            event_path(&plan.control, "finish")?
                .try_exists()
                .map_err(Into::into)
        },
        "the parent to acknowledge native completion",
    )?;
    drop(held);
    Ok(())
}
