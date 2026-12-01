//! Verify, resume and durably commit receiver chunk prefixes.
use super::Receive;
use crate::group::file_transfer::{
    protocol::{CHUNK, Kind},
    storage::{
        CHECKPOINT_LIMIT, FORMAT,
        confined::{exists, open_file, read_json, regular, sync_dir, write_json},
        integrity::{NO_CANCEL, cancelled, digest, file_name, finished_hash, hash_prefix},
    },
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::{
    io::{Seek, SeekFrom, Write},
    sync::atomic::AtomicBool,
};

fn checkpoint_name(index: u32) -> String {
    format!("p{index:08x}.json")
}

#[derive(Deserialize, Serialize)]
struct Checkpoint {
    format: u16,
    id: String,
    index: u32,
    offset: u64,
    sha256: String,
}

impl Receive {
    fn size_hash(&self, index: u32) -> Result<(u64, &str)> {
        let entry = self
            .manifest
            .entries
            .get(index as usize)
            .context("Unknown received file")?;
        let Kind::File { size, sha256 } = &entry.kind else {
            bail!("The requested entry is not a file");
        };
        Ok((*size, sha256))
    }

    pub fn position(&mut self, index: u32) -> Result<(u64, String)> {
        self.position_with_cancel(index, &NO_CANCEL)
    }

    pub fn position_with_cancel(
        &mut self,
        index: u32,
        cancel: &AtomicBool,
    ) -> Result<(u64, String)> {
        cancelled(cancel)?;
        let (size, expected) = self.size_hash(index)?;
        let expected = expected.to_owned();
        let (stage, blobs) = self.active()?;
        if let Some((offset, hash)) = self.checked.get(&index) {
            let file = open_file(blobs, file_name(index), true, false)?;
            let length = regular(&file, true)?.len();
            ensure!(length >= *offset, "The saved transfer data is incomplete");
            if length > *offset {
                file.set_len(*offset)?;
                file.sync_all()?;
            }
            return Ok((*offset, finished_hash(hash)));
        }
        let checkpoint = if exists(stage, &checkpoint_name(index))? {
            read_json::<Checkpoint>(stage, &checkpoint_name(index), CHECKPOINT_LIMIT)?
        } else {
            Checkpoint {
                format: FORMAT,
                id: self.manifest.id.clone(),
                index,
                offset: 0,
                sha256: digest(&[]),
            }
        };
        ensure!(
            checkpoint.format == FORMAT
                && checkpoint.id == self.manifest.id
                && checkpoint.index == index
                && checkpoint.offset <= size,
            "The saved transfer checkpoint is invalid"
        );
        let name = file_name(index);
        let found = exists(blobs, &name)?;
        let mut file = if found {
            open_file(blobs, &name, true, false)?
        } else {
            ensure!(checkpoint.offset == 0, "The saved transfer data is missing");
            open_file(blobs, &name, true, true)?
        };
        ensure!(
            regular(&file, true)?.len() >= checkpoint.offset,
            "The saved transfer data is incomplete"
        );
        let hash = hash_prefix(&mut file, checkpoint.offset, cancel)?;
        ensure!(
            finished_hash(&hash) == checkpoint.sha256,
            "The saved transfer data failed verification"
        );
        if checkpoint.offset == size {
            ensure!(
                finished_hash(&hash) == expected,
                "The saved transfer file failed verification"
            );
        }
        // Bytes after the last flushed checkpoint were never acknowledged.
        file.set_len(checkpoint.offset)?;
        file.sync_all()?;
        if !found {
            sync_dir(blobs)?;
        }
        let result = (checkpoint.offset, checkpoint.sha256);
        self.checked.insert(index, (checkpoint.offset, hash));
        Ok(result)
    }

    pub fn write(&mut self, index: u32, offset: u64, bytes: &[u8], sha256: &str) -> Result<u64> {
        ensure!(
            !bytes.is_empty() && bytes.len() <= CHUNK && digest(bytes) == sha256,
            "The received file chunk failed verification"
        );
        let (size, expected) = self.size_hash(index)?;
        let expected = expected.to_owned();
        let (committed, _) = self.position(index)?;
        ensure!(
            offset == committed
                && offset
                    .checked_add(bytes.len() as u64)
                    .is_some_and(|next| next <= size),
            "The received file chunk has an invalid offset"
        );
        let mut hash = self.checked[&index].1.clone();
        hash.update(bytes);
        let next = offset + bytes.len() as u64;
        let checksum = finished_hash(&hash);
        if next == size {
            ensure!(
                checksum == expected,
                "The received file failed verification"
            );
        }
        let (stage, blobs) = self.active()?;
        let mut file = open_file(blobs, file_name(index), true, false)?;
        ensure!(
            regular(&file, true)?.len() == offset,
            "The saved transfer data changed while receiving"
        );
        file.seek(SeekFrom::Start(offset))?;
        file.write_all(bytes)?;
        file.sync_all()?;
        write_json(
            stage,
            &checkpoint_name(index),
            &Checkpoint {
                format: FORMAT,
                id: self.manifest.id.clone(),
                index,
                offset: next,
                sha256: checksum,
            },
        )?;
        self.checked.insert(index, (next, hash));
        Ok(next)
    }
}
