//! On-demand filesystem files retain the existing atomic CF_HDROP publication.
//! Only a data read or an explicit out-of-root Move starts the remote provider.
#[cfg(test)]
#[path = "cloud_tests.rs"]
mod native_tests;

mod callbacks;
mod cleanup;
mod hydration;
mod move_target;
mod move_transaction;
mod paths;
mod publication;
mod responses;
mod root;
mod state;
#[cfg(test)]
mod tests;
mod worker;

pub(super) use publication::{owns_path, owns_paths, publish};

use std::{sync::atomic::AtomicUsize, time::Duration};
use windows::Win32::Foundation::NTSTATUS;

const ROOT_LIMIT: usize = 32;
const REQUEST_LIMIT: usize = 32;
const RETIRED_TTL: Duration = Duration::from_secs(300);
const NATIVE_DEADLINE: Duration = Duration::from_secs(50);
const HEARTBEAT: Duration = Duration::from_secs(5);
const BLOCK: usize = 64 * 1024;
const REPARSE: u32 = 0x400;
const DIRECTORY: u32 = 0x10;
const NOT_INDEXED: u32 = 0x2000;
const STATUS_OK: NTSTATUS = NTSTATUS(0);
const STATUS_FAILED: NTSTATUS = NTSTATUS(0xc000cf00u32 as i32);
const STATUS_CANCELLED: NTSTATUS = NTSTATUS(0xc0000120u32 as i32);
const MARKER: &str = ".desk-switch-root";
static LIVE_ROOTS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_WORKERS: AtomicUsize = AtomicUsize::new(0);
