//! Persists admission and voter state before any corresponding acknowledgement.

use super::Control;
use crate::{
    config,
    group::{consensus::HardState, model},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::Path};

pub(super) const DURABLE: &str = "workspace-consensus.json";
const ADMISSION: &str = "workspace-admission.json";
pub(super) const LOCATIONS: &str = "workspace-locations.json";

#[derive(Debug)]
pub(super) struct LocalStateFailure(anyhow::Error);
impl std::fmt::Display for LocalStateFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Workspace storage failed: {:#}", self.0)
    }
}
impl std::error::Error for LocalStateFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}
pub(super) fn local_failure(error: anyhow::Error) -> anyhow::Error {
    LocalStateFailure(error).into()
}

#[derive(Clone, Eq, PartialEq)]
pub(super) struct DurableStamp {
    term: u64,
    vote: Option<String>,
    commit: u64,
    base: (u64, u64),
    tail: Option<(u64, u64)>,
    length: usize,
    configuration: crate::group::consensus::Configuration,
    learners: BTreeSet<String>,
}
impl From<&HardState> for DurableStamp {
    fn from(value: &HardState) -> Self {
        Self {
            term: value.term,
            vote: value.voted_for.clone(),
            commit: value.commit_index,
            base: (value.snapshot_index, value.snapshot_term),
            tail: value.entries.last().map(|entry| (entry.index, entry.term)),
            length: value.entries.len(),
            configuration: value.configuration.clone(),
            learners: value.learners.clone(),
        }
    }
}

/// A vote/log acknowledgement must follow durable storage, not a queued write.
pub(super) fn durable_save(dir: &Path, hard: &HardState) -> Result<()> {
    durable_write(dir, DURABLE, &serde_json::to_string(hard)?)
}

fn durable_write(dir: &Path, name: &str, contents: &str) -> Result<()> {
    let path = dir.join(name);
    #[cfg(windows)]
    {
        use std::io::Write;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            #[link_name = "MoveFileExW"]
            fn move_file_ex_w(from: *const u16, to: *const u16, flags: u32) -> i32;
        }
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let temporary = dir.join(format!(
            ".workspace-vote-{}-{nonce}.tmp",
            std::process::id()
        ));
        let result = (|| {
            let mut file = std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(contents.as_bytes())?;
            file.sync_all()?;
            drop(file);
            use std::os::windows::ffi::OsStrExt;
            let source = temporary
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>();
            let destination = path
                .as_os_str()
                .encode_wide()
                .chain(Some(0))
                .collect::<Vec<_>>();
            // Same-directory atomic replace, with the move completed on disk
            // before any vote/log acknowledgement leaves this process.
            ensure!(
                // SAFETY: both paths are NUL-terminated UTF-16 buffers that outlive the
                // call, and the flags request a replace inside the same directory.
                unsafe { move_file_ex_w(source.as_ptr(), destination.as_ptr(), 0x1 | 0x8) } != 0,
                "Saving workspace voting state: {}",
                std::io::Error::last_os_error()
            );
            Ok::<(), anyhow::Error>(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&temporary);
        }
        result?;
    }
    #[cfg(not(windows))]
    config::write_atomic(&path, contents)?;
    std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)?
        .sync_all()?;
    #[cfg(unix)]
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[derive(Deserialize, Serialize)]
struct Admission {
    own: String,
    workspace_id: String,
}
pub(super) fn admission(dir: &Path, own: &str) -> Result<Option<String>> {
    let path = dir.join(ADMISSION);
    match std::fs::metadata(&path) {
        Ok(metadata) => ensure!(
            metadata.is_file() && metadata.len() <= 4096,
            "Invalid workspace admission record"
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    }
    let record: Admission = serde_json::from_slice(&std::fs::read(path)?)?;
    model::valid_key(&record.workspace_id)?;
    ensure!(
        record.own == own,
        "Workspace admission belongs to a different identity"
    );
    Ok(Some(record.workspace_id))
}

impl Control {
    pub(super) fn persist(&mut self) -> Result<()> {
        if let Some(engine) = &self.engine {
            if self.admission.as_deref() != Some(engine.hard_state().workspace_id.as_str()) {
                let record = Admission {
                    own: self.own.clone(),
                    workspace_id: engine.hard_state().workspace_id.clone(),
                };
                durable_write(&self.dir, ADMISSION, &serde_json::to_string(&record)?)
                    .map_err(local_failure)?;
                self.admission = Some(record.workspace_id);
            }
            let stamp = DurableStamp::from(engine.hard_state());
            if self.saved.as_ref() != Some(&stamp) {
                #[cfg(test)]
                if self.fail_commit_persist
                    && self
                        .saved
                        .as_ref()
                        .is_some_and(|previous| stamp.commit > previous.commit)
                {
                    self.fail_commit_persist = false;
                    return Err(local_failure(
                        std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "Injected workspace commit storage failure",
                        )
                        .into(),
                    ));
                }
                durable_save(&self.dir, engine.hard_state()).map_err(local_failure)?;
                self.saved = Some(stamp);
            }
        }
        Ok(())
    }

    pub(super) fn save_locations(&self) -> Result<()> {
        config::write_atomic(
            &self.dir.join(LOCATIONS),
            &serde_json::to_string(&self.locations)?,
        )
        .map_err(local_failure)
    }
}
