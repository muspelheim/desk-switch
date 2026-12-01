//! Workspace presentation state shared by the desktop views and use cases.

mod actions;
mod connection;
mod diagnostics;
mod invite;
mod overview;
mod routing;
mod settings;
mod sharing;

use super::group_data::Data;
use crate::{
    group::{model::Workspace, net::Service},
    workspace::{self, Node},
};
use std::collections::BTreeMap;

use invite::{AddMode, AddPending};

#[derive(Default)]
pub(super) struct Group {
    pub compat: super::group_compat::Compat,
    pub service: Option<Service>,
    pub workspace: Option<Workspace>,
    pub selected: String,
    remove_confirmation: Option<String>,
    reset_confirmation: bool,
    pub(super) removed: bool,
    requests: std::collections::VecDeque<(std::time::Instant, crate::group::net::Request)>,
    pub data: Data,
    pub(super) coordination: Option<Coordination>,
    pub(super) file_transfer: Option<crate::group::file_transfer::Service>,
    pub layout_editor: super::group_layout::Editor,
    network_log: std::collections::VecDeque<String>,
    network_reconnecting: std::collections::BTreeSet<String>,
    pub(super) incompatible_workspaces: BTreeMap<String, String>,
    pub return_pending: bool,
    return_request: Option<u64>,
    return_retry_at: Option<std::time::Instant>,
    input_notice: Option<String>,
    pub(super) probe: Option<workspace::hardware::Probe>,
    last_node: Option<Node>,
    last_volume: Option<workspace::AudioLevel>,
    last_ready: u64,
    pub(super) input_ready: u64,
    pub(super) monitor_wait: Option<(u64, std::time::Instant)>,
    pub(super) monitor_error: Option<String>,
    pub(super) monitor_observed: Option<String>,
    pub(super) monitor_notice_id: Option<(String, u64)>,
    pub(super) monitor_history: std::collections::VecDeque<String>,
    pub(super) monitor_loaded: Option<(String, u64)>,
    pub(super) monitor_attempt: Option<super::group_monitor::Attempt>,
    pub(super) monitor_result: Option<(super::group_monitor::Attempt, Option<String>)>,
    pub(super) monitor_reply_at: Option<std::time::Instant>,
    pub reply_target: Option<String>,
    pub cable_target: Option<String>,
    pub update_target: Option<String>,
    pub monitor_read_reply: Option<(String, u64)>,
    pub(super) monitor_job: Option<super::worker::Worker>,
    pub(super) monitor_prepare: Option<super::group_monitor::Preparation>,
    pub preview: bool,
    pub add_open: bool,
    add_mode: AddMode,
    add_pending: Option<AddPending>,
    add_result: Option<(String, bool)>,
    #[cfg(target_os = "linux")]
    input_permission_retries: std::collections::BTreeSet<String>,
    manual: String,
    pub clipboard: Option<crate::group::clipboard::Clipboard>,
}

#[derive(Clone, Copy)]
pub(super) struct Coordination {
    pub writable: bool,
    pub online: usize,
    pub quorum: usize,
}

impl Group {
    pub(super) fn writable(&self) -> bool {
        self.coordination.is_none_or(|status| status.writable)
    }

    fn log_network(&mut self, message: String) {
        let message = workspace::management::status_text(message, 288);
        if self.network_log.back() == Some(&message) {
            return;
        }
        if self.network_log.len() == 12 {
            self.network_log.pop_front();
        }
        self.network_log.push_back(message);
    }

    fn report_network(&self, node: &mut Node) {
        for message in &self.network_log {
            node.diagnostics.line("Workspace", message);
        }
    }

    pub(super) fn monitor_busy(&self) -> bool {
        self.monitor_job.is_some()
            || self.monitor_prepare.is_some()
            || self.monitor_wait.is_some()
            || self
                .workspace
                .as_ref()
                .is_some_and(Workspace::switch_pending)
    }
}
