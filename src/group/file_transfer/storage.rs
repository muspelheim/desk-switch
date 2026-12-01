//! Confined, durable storage for explicitly exported files and folders.
//!
//! Network requests name a random export and a numeric manifest entry, never a
//! local path. Exports are immutable owned snapshots. Receiver checkpoints are
//! committed only after the corresponding bytes have been flushed, and are
//! checked against the on-disk prefix before resuming.

mod cancellation;
mod confined;
mod export;
mod integrity;
mod receive;
mod source;
pub(crate) mod source_move;
#[cfg(test)]
mod test_support;

pub(super) use cancellation::{remember_cancel, was_cancelled};
pub(crate) use confined::{
    absolute_directory, directory, exists, no_links, open_file, read_json, sync_dir, write_json,
};
pub(super) use export::Export;
pub(super) use receive::Receive;
pub(crate) use source::{SourceMetadata, SourceSelection};

use std::sync::atomic::AtomicU64;

const FORMAT: u16 = 1;
const CHECKPOINT_LIMIT: usize = 4096;
static TEMP: AtomicU64 = AtomicU64::new(1);
