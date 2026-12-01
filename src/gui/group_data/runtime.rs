//! Polls native workers and reconciles their lifetimes with the desired plan.

use super::{
    Data, Kind, Spec,
    plan::equivalent,
    profile::configure,
    task::{SessionEffect, Task},
};
use crate::gui::worker::Worker;
use eframe::egui;
use std::{
    collections::{BTreeMap, btree_map::Entry},
    path::Path,
    time::{Duration, Instant},
};

/// A stopping input worker should release its capture before its replacement starts.
const STOP_POLL_INTERVAL: Duration = Duration::from_millis(50);
const BUSY_POLL_INTERVAL: Duration = Duration::from_millis(200);
const MAX_INPUT_RESTARTS: u8 = 3;
/// Back off after each native worker failure to avoid restarting a disconnected device in a loop.
const INPUT_RESTART_BACKOFF: Duration = Duration::from_secs(3);
/// A rejected or unavailable coordinator must not suppress local recovery indefinitely.
const CYCLE_TIMEOUT: Duration = Duration::from_secs(2);

impl Data {
    pub fn tick(&mut self, desired: BTreeMap<String, Spec>, root: &Path, ctx: &egui::Context) {
        self.input = None;
        self.input_notice = None;
        self.input_recovered = false;
        self.audio_playing = false;
        self.microphone_active = false;
        self.poll_workers(&desired, ctx);
        let restart_counts = self.retire_finished_workers(&desired);
        self.reconcile_workers(desired, &restart_counts, root, ctx);
    }

    fn poll_workers(&mut self, desired: &BTreeMap<String, Spec>, ctx: &egui::Context) {
        for (name, task) in &mut self.tasks {
            let Some(wanted) = desired
                .get(name)
                .filter(|wanted| equivalent(&task.spec, wanted))
            else {
                // A hotplug can remove the source or reverse this link's role.
                // Release the old capture before consuming its queued events:
                // its final recovery must not return the new owner's input.
                task.worker.stop();
                task.worker.poll();
                if !task.worker.settled() {
                    ctx.request_repaint_after(STOP_POLL_INTERVAL);
                }
                continue;
            };
            if task.worker.poll() {
                self.error = task.worker.logs.back().cloned();
                if task.spec.kind == Kind::Input {
                    self.input_notice = self.error.clone();
                    task.switch_failed = true;
                    task.switched = false;
                    task.was_remote = false;
                    if task.manual_return.is_none() && task.restart_count < MAX_INPUT_RESTARTS {
                        task.restart_count += 1;
                        task.retry_after = Some(
                            Instant::now()
                                + INPUT_RESTART_BACKOFF * u32::from(task.restart_count).pow(2),
                        );
                    }
                }
            }
            task.spec.input_request = wanted.input_request;
            while let Some(session) = task.worker.input_sessions.pop_front() {
                match task.input_session(session) {
                    SessionEffect::ManualReturn(request) => {
                        self.returned = true;
                        self.manual_request = Some(request);
                        self.input_recovered = false;
                    }
                    SessionEffect::Recovering => self.input_recovered = false,
                    SessionEffect::Recovered => self.input_recovered = true,
                    SessionEffect::None => {}
                }
            }
            while let Some((activation, completed)) = task.worker.return_results.pop_front() {
                if task.coordinated_return == Some(activation) {
                    task.coordinated_return = None;
                    if completed {
                        task.was_remote = false;
                        task.switched = false;
                        task.local_entry = None;
                    }
                }
            }
            if wanted.generation != task.spec.generation && !task.worker.running() {
                task.restart_requested = true;
                task.restart_count = 0;
                task.retry_after = None;
            }
            if let Some(retry) = task.retry_after {
                let remaining = retry.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    task.restart_requested = true;
                    task.retry_after = None;
                } else {
                    ctx.request_repaint_after(remaining);
                }
            }
            if task.worker.cycle_input {
                task.worker.cycle_input = false;
                let position = task.worker.cycle_input_position.take();
                if task.spec.input_host() {
                    task.cycling = true;
                    task.cycle_since = Some(Instant::now());
                    self.cycle = true;
                    self.cycle_position = position;
                }
            }
            if let Some(crossing) = task.worker.crossing.take()
                && task.spec.input_host()
                && crossing.activation == task.spec.generation
            {
                task.cycling = true;
                task.cycle_since = Some(Instant::now());
                self.crossing = Some(crossing);
            }
            if let Some((activation, error)) = task.worker.display_error.take()
                && activation == task.spec.generation
            {
                // A failed optional placement leaves the current input session
                // usable. It must not become an emergency return or disconnect.
                self.error = Some(error);
                self.input_notice = self.error.clone();
            }
            if task.cycling
                && task
                    .cycle_since
                    .is_some_and(|started| started.elapsed() >= CYCLE_TIMEOUT)
            {
                task.cycling = false;
                task.cycle_since = None;
            }
            if task.spec.kind == Kind::Input {
                self.input = task.worker.input_status;
                if task.spec.input_host() {
                    if task.worker.input_status == Some(crate::lifecycle::InputStatus::Peer) {
                        task.was_remote = true;
                    }
                    if task.was_remote
                        && task.worker.input_status == Some(crate::lifecycle::InputStatus::Here)
                        && task.coordinated_return.is_none()
                        && !task.cycling
                        && !task.worker.stopping
                    {
                        task.was_remote = false;
                        task.switched = false;
                    }
                }
                if let Some(error) = task.worker.new_switch_error.take() {
                    task.switch_failed = true;
                    self.error = Some(error);
                    self.input_notice = self.error.clone();
                }
            }
            if let Some(level) = task.worker.output_level.changed.take() {
                self.volume = Some(level);
            }
            if task.worker.running() && !task.worker.stopping {
                self.audio_playing |=
                    matches!(task.spec.kind, Kind::AudioSend | Kind::AudioReceive)
                        && task.worker.audio_playing;
                self.microphone_active |= matches!(
                    task.spec.kind,
                    Kind::MicrophoneSend | Kind::MicrophoneReceive
                ) && task.worker.audio_playing;
            }
        }
    }

    fn retire_finished_workers(
        &mut self,
        desired: &BTreeMap<String, Spec>,
    ) -> BTreeMap<String, u8> {
        let restart_counts = self
            .tasks
            .iter()
            .filter(|(_, task)| task.restart_requested)
            .map(|(name, task)| (name.clone(), task.restart_count))
            .collect::<BTreeMap<_, _>>();
        self.tasks.retain(|name, task| {
            !task.worker.settled()
                || (!task.restart_requested
                    && desired
                        .get(name)
                        .is_some_and(|spec| equivalent(&task.spec, spec)))
        });
        restart_counts
    }

    fn reconcile_workers(
        &mut self,
        desired: BTreeMap<String, Spec>,
        restart_counts: &BTreeMap<String, u8>,
        root: &Path,
        ctx: &egui::Context,
    ) {
        for (name, spec) in desired {
            if spec.kind == Kind::Input
                && self
                    .manual_request
                    .is_some_and(|request| spec.input_returned || spec.input_request > request)
            {
                self.manual_request = None;
            }
            let task = match self.tasks.entry(name) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let worker = match configure(root, &spec)
                        .and_then(|dir| Worker::start(spec.kind, &spec.args, &dir, ctx))
                    {
                        Ok(worker) => worker,
                        Err(error) => {
                            self.error = Some(format!("{error:#}"));
                            continue;
                        }
                    };
                    let manual = self.manual_request.filter(|_| spec.kind == Kind::Input);
                    let restart_count = restart_counts.get(entry.key()).copied().unwrap_or(0);
                    entry.insert(Task::new(spec.clone(), worker, manual, restart_count))
                }
            };
            if task.worker.stopping {
                ctx.request_repaint_after(STOP_POLL_INTERVAL);
                continue;
            }
            task.reconcile(&spec, &mut self.error);
            if task.worker.needs_poll() {
                ctx.request_repaint_after(BUSY_POLL_INTERVAL);
            }
        }
    }
}

#[cfg(test)]
mod tests;
