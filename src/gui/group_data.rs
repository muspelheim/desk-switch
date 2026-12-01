//! Reconciles workspace routes with local native input and audio services.

mod plan;
mod profile;
mod runtime;
mod task;

use super::worker::Kind;
use crate::{
    config,
    group::model::Workspace,
    workspace::{self, AudioLevel, hardware::InputEndpoint},
};
use anyhow::Result;
use std::{collections::BTreeMap, path::PathBuf};

use plan::desired_with_routes;
use task::Task;

#[derive(Clone, PartialEq)]
pub(super) struct Spec {
    name: String,
    peer: String,
    pub(super) kind: Kind,
    input_role: Option<config::Role>,
    args: Vec<String>,
    capture: Vec<PathBuf>,
    keyboard: Option<PathBuf>,
    mouse: Option<PathBuf>,
    sharing: config::InputSharing,
    cursor: bool,
    edge: bool,
    #[cfg(target_os = "linux")]
    absolute_input: bool,
    routes: crate::edge::Routes,
    entry: Option<u16>,
    display_entry: Option<crate::edge::Entry>,
    generation: u64,
    desired_remote: bool,
    input_returned: bool,
    input_request: u64,
    activate: bool,
    native: Option<AudioLevel>,
}
impl Spec {
    fn input_host(&self) -> bool {
        self.input_role == Some(config::Role::Host)
    }

    fn switched_after_generation(
        &self,
        status: Option<crate::lifecycle::InputStatus>,
        switched: bool,
    ) -> bool {
        // Peer means forwarding only on the host. A receiver reports Peer as
        // soon as it authenticates, before it receives an input transfer.
        self.input_host()
            && (status == Some(crate::lifecycle::InputStatus::Peer)
                || (!self.desired_remote && switched))
    }

    fn return_host_input(&self, switched: bool) -> bool {
        self.input_host() && !self.desired_remote && switched
    }
}

#[derive(Default)]
pub(super) struct Data {
    tasks: BTreeMap<String, Task>,
    routing_cache: crate::group::layout::RoutingCache,
    pub error: Option<String>,
    pub input_notice: Option<String>,
    pub input_recovered: bool,
    manual_request: Option<u64>,
    pub cycle: bool,
    pub cycle_position: Option<u16>,
    pub crossing: Option<crate::edge::Crossing>,
    pub returned: bool,
    pub volume: Option<AudioLevel>,
    pub input: Option<crate::lifecycle::InputStatus>,
    pub audio_playing: bool,
    pub microphone_active: bool,
}

impl Data {
    pub fn desired(
        &mut self,
        state: &Workspace,
        own: &str,
        inputs: &[InputEndpoint],
        cursor: bool,
    ) -> Result<BTreeMap<String, Spec>> {
        let routes = self.routing_cache.routes_for(state, own);
        desired_with_routes(state, own, inputs, cursor, routes)
    }

    pub fn emergency(&mut self) -> Result<()> {
        let mut result = Ok(());
        for task in self.tasks.values_mut().filter(|task| {
            task.spec.kind == Kind::Input && task.worker.running() && !task.worker.stopping
        }) {
            if let Err(error) = task.worker.command("emergency") {
                result = Err(error);
            }
        }
        result
    }

    pub fn report(&self, node: &mut workspace::Node) {
        node.input = self.input;
        node.audio_playing = self.audio_playing;
        node.microphone_active = self.microphone_active;
        node.input_error = None;
        node.audio_error = None;
        node.microphone_error = None;
        for task in self.tasks.values().filter(|task| !task.worker.stopping) {
            let error = task.worker.switch_error.clone().or_else(|| {
                (task.worker.exit_ok == Some(false))
                    .then(|| task.worker.logs.back().cloned())
                    .flatten()
            });
            let field = match task.spec.kind {
                Kind::Input => &mut node.input_error,
                Kind::AudioSend | Kind::AudioReceive => &mut node.audio_error,
                Kind::MicrophoneSend | Kind::MicrophoneReceive => &mut node.microphone_error,
                _ => continue,
            };
            if let Some(mut error) = error {
                error.truncate(error.floor_char_boundary(2048));
                field.get_or_insert(error);
            }
            let service = match task.spec.kind {
                Kind::Input => "Input",
                Kind::AudioSend => "Audio send",
                Kind::AudioReceive => "Audio receive",
                Kind::MicrophoneSend => "Microphone send",
                Kind::MicrophoneReceive => "Microphone receive",
                _ => unreachable!(),
            };
            for line in task
                .worker
                .logs
                .iter()
                .skip(task.worker.logs.len().saturating_sub(4))
            {
                node.diagnostics.line(service, line);
            }
        }
    }
    pub fn stop(&mut self) {
        for task in self.tasks.values_mut() {
            task.worker.stop();
        }
    }
    pub fn quiet(&self) -> bool {
        self.tasks.values().all(|task| task.worker.settled())
    }
    pub fn force_stop(&mut self) {
        for task in self.tasks.values_mut() {
            task.worker.force_stop();
        }
    }
    pub fn retry(&mut self) {
        for task in self.tasks.values_mut() {
            if task.switch_failed || !task.worker.running() {
                task.restart_requested = true;
                task.restart_count = 0;
                task.retry_after = None;
                task.worker.stop();
            }
        }
        self.error = None;
    }
    #[cfg(target_os = "linux")]
    pub fn restart_input(&mut self) {
        for task in self
            .tasks
            .values_mut()
            .filter(|task| task.spec.kind == Kind::Input)
        {
            task.restart_requested = true;
            task.restart_count = 0;
            task.retry_after = None;
            task.worker.stop();
        }
    }
    #[cfg(target_os = "linux")]
    pub fn permission_denied(&self) -> bool {
        self.tasks.values().any(|task| {
            task.spec.input_host()
                && task.worker.age() >= std::time::Duration::from_secs(2)
                && task
                    .worker
                    .logs
                    .iter()
                    .any(|line| super::input_permission_error(line))
        })
    }
    #[cfg(target_os = "linux")]
    pub fn permission_retry_after(&self) -> Option<std::time::Duration> {
        self.tasks.values().find_map(|task| {
            let delay = std::time::Duration::from_secs(2);
            (task.spec.input_host()
                && task.worker.age() < delay
                && task
                    .worker
                    .logs
                    .iter()
                    .any(|line| super::input_permission_error(line)))
            .then(|| delay.saturating_sub(task.worker.age()))
        })
    }
    #[cfg(target_os = "linux")]
    pub fn input_permission_paths(&self) -> Vec<PathBuf> {
        self.tasks
            .values()
            .find(|task| task.spec.input_host())
            .map(|task| task.spec.capture.clone())
            .unwrap_or_default()
    }
}
