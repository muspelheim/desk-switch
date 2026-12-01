//! Shared chunk integrity functions for immutable snapshots and receive stages.
use anyhow::{Result, ensure};
use cap_std::fs::File;
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Seek, SeekFrom},
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) const BUFFER: usize = 64 * 1024;
pub(super) static NO_CANCEL: AtomicBool = AtomicBool::new(false);

// Cancellation must interrupt hash verification between buffer reads.
#[cfg(test)]
thread_local! {
    pub(super) static HASH_BUFFERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static AFTER_HASH_BUFFER: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

pub(super) fn cancelled(cancel: &AtomicBool) -> Result<()> {
    ensure!(
        !cancel.load(Ordering::Acquire),
        "The file transfer was cancelled"
    );
    Ok(())
}

pub(super) fn hash_prefix(file: &mut File, length: u64, cancel: &AtomicBool) -> Result<Sha256> {
    file.seek(SeekFrom::Start(0))?;
    let mut left = length;
    let mut buffer = [0; BUFFER];
    let mut hash = Sha256::new();
    while left != 0 {
        cancelled(cancel)?;
        let count = usize::try_from(left.min(BUFFER as u64))?;
        file.read_exact(&mut buffer[..count])?;
        hash.update(&buffer[..count]);
        left -= count as u64;
        #[cfg(test)]
        {
            HASH_BUFFERS.with(|count| count.set(count.get() + 1));
            AFTER_HASH_BUFFER.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook();
                }
            });
        }
    }
    Ok(hash)
}

pub(super) fn finished_hash(hash: &Sha256) -> String {
    format!("{:x}", hash.clone().finalize())
}

pub(super) fn file_name(index: u32) -> String {
    format!("f{index:08x}")
}
