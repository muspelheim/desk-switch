//! User-authorized file exports over independent trusted-member connections.
//! Original paths stay local; peers can request only a verified export's indices.
mod lazy;
pub mod protocol;
mod source_trash;
pub(crate) mod storage;
#[cfg(all(test, windows))]
pub(crate) mod hosted_source_move {
    pub(crate) use super::source_trash::with_hosted_native_trash;
    pub(crate) use super::storage::SourceSelection;
    pub(crate) use super::storage::source_move::{SourceMoveBinding, SourceMoveState};
}
#[cfg(test)]
mod tests;
mod transport;

mod connection;
mod control;
mod incoming;
mod jobs;
mod outgoing;
mod receive;
mod runtime;
mod service;

use crate::config;
use anyhow::{Context, Result};
use protocol::{Manifest, Stamp};
pub use protocol::{Operation, Origin};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{Semaphore, mpsc, watch};

const PORT: u16 = 45881;
const MAX_JOBS: usize = 128;
const ACTIVE: usize = 4;
const CHUNKS_IN_FLIGHT: usize = 8;
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Direction {
    Sending,
    Receiving,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Phase {
    Preparing,
    Connecting,
    Transferring,
    Paused,
    Verifying,
    Completed,
    Cancelled,
    Failed,
}
impl Phase {
    fn terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled | Self::Failed)
    }
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum PasteStage {
    Preparing,
    Receiving,
    Paused,
    Verifying,
    Delivered,
    RemovingOriginals,
    OriginalsRetained,
    Moved,
    Cancelled,
    Failed,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum PauseReason {
    User,
    Peer,
    Connection,
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct PasteView {
    pub operation: Operation,
    pub stage: PasteStage,
    pub destination: Option<String>,
    pub reports_completion: bool,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FileEvent {
    /// Emitted once after the locally requested operation exists in snapshot().
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    PasteStarted {
        id: String,
    },
    SendStarted {
        id: String,
    },
}
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Transfer {
    pub id: String,
    pub peer: String,
    pub direction: Direction,
    pub origin: Origin,
    pub name: String,
    pub phase: Phase,
    pub bytes: u64,
    pub total: u64,
    pub files: u32,
    pub error: Option<String>,
    pub paths: Vec<PathBuf>,
    pub clipboard_ready: bool,
    pub clipboard_pending: bool,
    pub clipboard_skipped: bool,
    #[serde(default)]
    pub paste: Option<PasteView>,
    #[serde(default)]
    pub pause_reason: Option<PauseReason>,
    #[serde(default)]
    pub current_name: Option<String>,
    #[serde(default)]
    pub recovery_paths: Vec<PathBuf>,
}
#[derive(Clone, Debug)]
pub struct Peer {
    pub address: SocketAddr,
    pub online: bool,
}
#[derive(Clone, Debug, Default)]
pub struct TrustSnapshot {
    pub workspace_id: String,
    pub own: String,
    pub peers: BTreeMap<String, Peer>,
    pub clipboard_enabled: bool,
}
#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Record {
    workspace: String,
    export: String,
    stamp: Option<Stamp>,
    created: u64,
    manifest: Option<Manifest>,
    view: Transfer,
    #[serde(default)]
    cancel_notified: bool,
    #[serde(default)]
    user_paused: bool,
    #[serde(default)]
    peer_paused: bool,
    #[serde(default)]
    offer: Option<String>,
    #[serde(default)]
    operation: Operation,
    #[serde(default)]
    native_move: Option<lazy::MoveReceipt>,
    #[serde(default)]
    move_binding: Option<storage::source_move::SourceMoveBinding>,
    #[serde(default)]
    move_outcome: Option<protocol::MoveOutcome>,
    /// Captured only by an actual demand while the original native Cut is live.
    #[serde(default)]
    move_grant: Option<lazy::MoveGrant>,
}
struct Job {
    record: Mutex<Record>,
    persist: Mutex<()>,
    running: AtomicBool,
    cancel: AtomicBool,
    cancelled: tokio::sync::Notify,
    retry: Mutex<Instant>,
    last_wake: Mutex<Instant>,
    cleaned: AtomicBool,
    cleaning: AtomicBool,
    reserved: AtomicBool,
    control_running: AtomicBool,
    paused: Mutex<bool>,
    pause_changed: Condvar,
    move_finalizer: tokio::sync::Mutex<()>,
}
impl Job {
    fn new(record: Record) -> Self {
        let cancelled = record.view.phase == Phase::Cancelled;
        let paused = record.user_paused || record.peer_paused;
        Self {
            record: Mutex::new(record),
            persist: Mutex::new(()),
            running: AtomicBool::new(false),
            cancel: AtomicBool::new(cancelled),
            cancelled: Default::default(),
            retry: Mutex::new(Instant::now()),
            last_wake: Mutex::new(Instant::now()),
            cleaned: AtomicBool::new(false),
            cleaning: AtomicBool::new(false),
            reserved: AtomicBool::new(false),
            control_running: AtomicBool::new(false),
            paused: Mutex::new(paused),
            pause_changed: Condvar::new(),
            move_finalizer: tokio::sync::Mutex::new(()),
        }
    }
}
struct Running(Arc<Job>);
impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::Release);
    }
}
enum ClipboardEvent {
    Begin(String),
    Ready(String, Vec<PathBuf>),
    Cancel(String),
    Offer(crate::group::clipboard_files::provider::RemoteOffer),
}
struct Core {
    dir: PathBuf,
    downloads: PathBuf,
    identity: config::Identity,
    trust: Mutex<TrustSnapshot>,
    jobs: Mutex<BTreeMap<String, Arc<Job>>>,
    clipboard: Mutex<VecDeque<ClipboardEvent>>,
    latest: Mutex<Option<Stamp>>,
    wake_desktop: Box<dyn Fn() + Send + Sync>,
    slots: Arc<Semaphore>,
    prepare: Arc<Semaphore>,
    stopping: AtomicBool,
    error: Mutex<Option<String>>,
    notice: Mutex<Option<String>>,
    collected: Mutex<BTreeSet<String>>,
    garbage: Mutex<Vec<(String, String)>>,
    reservations: Mutex<BTreeMap<String, u64>>,
    events: Mutex<VecDeque<FileEvent>>,
    lazy: Mutex<lazy::State>,
    pending_results: Mutex<
        VecDeque<(
            Arc<lazy::Session>,
            crate::group::clipboard_files::provider::NativeResult,
        )>,
    >,
    commands: mpsc::Sender<Command>,
}
enum Command {
    Send {
        id: String,
        target: String,
        paths: Vec<PathBuf>,
    },
    CopiedSelection(Option<crate::group::clipboard_files::Selection>),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    NativeBegin(Arc<lazy::Fetch>),
    NativeResult(
        Arc<lazy::Session>,
        crate::group::clipboard_files::provider::NativeResult,
    ),
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    AcquireLease {
        offer: String,
        peer: String,
        lease: String,
    },
    ReleaseLease {
        offer: String,
        peer: String,
        lease: String,
    },
    Cancel(String),
    Pause(String),
    Resume(String),
    ClipboardReady(String, bool),
}
pub struct Service {
    core: Arc<Core>,
    commands: mpsc::Sender<Command>,
    trust: watch::Sender<TrustSnapshot>,
    stop: watch::Sender<bool>,
}
fn millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
fn new_id() -> Result<String> {
    let keys = snow::Builder::new(config::NOISE.parse()?).generate_keypair()?;
    Ok(config::hex(&keys.private[..16]))
}
fn job_id(export: &str, peer: &str) -> String {
    format!("{export}.{peer}")
}
fn validate_job_id(id: &str) -> Result<()> {
    let (export, peer) = id
        .split_once('.')
        .context("Invalid file transfer identity")?;
    protocol::valid_id(export)?;
    crate::group::model::valid_key(peer)
}
