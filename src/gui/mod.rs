//! Composes the desktop view model, feature views, and native adapters.

pub(crate) mod activity;
mod devices;
mod file_progress;
#[cfg(any(windows, target_os = "linux"))]
mod geometry;
mod group;
mod group_compat;
mod group_data;
mod group_layout;
mod group_monitor;
mod host;
#[cfg(target_os = "linux")]
mod linux_activation;
#[cfg(target_os = "linux")]
mod linux_tray;
#[cfg(target_os = "linux")]
mod linux_window;
mod management;
#[cfg(feature = "android-remote")]
mod mobile;
mod model;
mod paired_update;
mod popup;
#[cfg(debug_assertions)]
mod preview;
mod resources;
mod routing;
mod runtime;
mod session;
#[cfg(any(windows, target_os = "linux"))]
mod software;
mod splash;
mod topology;
mod transfer;
mod tray;
mod updates;
mod view;
mod window;
mod worker;
pub use host::{run, run_at};
#[cfg(debug_assertions)]
pub use preview::run as run_preview;

#[cfg(target_os = "linux")]
use devices::input_permission_error;
#[cfg(debug_assertions)]
use updates::update_failure_status;

use crate::platform::MonitorInfo;
use eframe::egui;
use model::{Form, Preferences};
use std::{path::PathBuf, sync::mpsc::Receiver, time::Instant};
use worker::{Kind, Worker};

#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Show,
    OpenFromTray,
    Switch,
    MonitorSwitch,
    MonitorSetup,
    Emergency,
    Sound,
    Quit,
    Hide,
    QuickOpen {
        x: i32,
        y: i32,
    },
    #[cfg(target_os = "linux")]
    TraySetup,
    QuickClose,
    FileTransfers,
    Quick(popup::Command),
}

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Application,
    Diagnostics,
}

#[derive(Clone, Copy)]
enum QueryKind {
    Monitors,
    #[cfg(target_os = "linux")]
    InputAccess,
    #[cfg(target_os = "linux")]
    NativeInputAccess,
}

/// Presentation state and use cases shared by the desktop views and host.
struct Desktop {
    #[cfg(feature = "android-remote")]
    mobile: mobile::Panel,
    group: group::Group,
    ctx: egui::Context,
    dir: PathBuf,
    prefs: Preferences,
    form: Form,
    page: Page,
    public_key: String,
    peer_key: String,
    input: Option<Worker>,
    monitor: Option<Worker>,
    audio: Option<Worker>,
    microphone: Option<Worker>,
    query: Option<(QueryKind, Worker)>,
    monitors: Vec<MonitorInfo>,
    notice: Option<(String, bool)>,
    device_notice: Option<(Kind, String)>,
    tray: Option<tray::Tray>,
    tray_error: Option<String>,
    #[cfg(target_os = "linux")]
    linux_tray: linux_tray::Integration,
    tray_snapshot: tray::State,
    quick: popup::Popup,
    transfers: transfer::Transfers,
    resources: Option<crate::group::resources::Service>,
    resource_panel: resources::Panel,
    file_progress: file_progress::Progress,
    monitor_setup_open: bool,
    actions: Receiver<Action>,
    hidden: bool,
    start_hidden: bool,
    tray_splash_pending: bool,
    quitting: bool,
    last_switch: Option<Instant>,
    startup_pending: bool,
    startup_valid: bool,
    local_update: updates::LocalUpdate,
    update_confirmation: bool,
    paired_update: Option<crate::workspace::update::Coordinator>,
    last_version_error: Option<String>,
    cable_open: bool,
    cable_remote: bool,
    cable_platform: crate::cable::Platform,
    cable_job: Option<crate::cable::Job>,
    cable_reply: Option<u64>,
    cable_result: Option<Result<PathBuf, String>>,
    cable_remote_done: bool,
    settings_remote: bool,
    management_pending: Option<management::Pending>,
    remote_updates: std::collections::BTreeMap<String, paired_update::RemoteUpdate>,
    presented: bool,
    discovery: Option<crate::discovery::Discovery>,
    discovered: std::collections::BTreeMap<String, crate::discovery::Peer>,
    discovery_error: Option<String>,
    pair: session::Pair,
    applied_mix: String,
    applied_microphone_volume: Option<u8>,
    quitting_since: Option<Instant>,
    #[cfg(debug_assertions)]
    preview: Option<crate::workspace::Node>,
    #[cfg(debug_assertions)]
    preview_scroll: f32,
    #[cfg(debug_assertions)]
    preview_popup: bool,
    #[cfg(debug_assertions)]
    preview_file_progress: bool,
}
