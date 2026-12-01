//! Applies live input intent and audio controls to a running worker.

use super::{Kind, Spec};
use crate::{gui::worker::Worker, lifecycle::InputStatus};
use std::time::Instant;

pub(super) struct Task {
    pub(super) spec: Spec,
    pub(super) worker: Worker,
    pub(super) switched: bool,
    pub(super) was_remote: bool,
    pub(super) cycling: bool,
    pub(super) cycle_since: Option<Instant>,
    pub(super) coordinated_return: Option<u64>,
    pub(super) switch_failed: bool,
    pub(super) restart_requested: bool,
    pub(super) local_entry: Option<u64>,
    pub(super) manual_return: Option<u64>,
    retry_after_auth: bool,
    pub(super) retry_after: Option<Instant>,
    pub(super) restart_count: u8,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum SessionEffect {
    Recovering,
    Recovered,
    ManualReturn(u64),
    None,
}
impl Task {
    pub(super) fn reconcile_intent(&mut self, wanted: &Spec) {
        if self
            .manual_return
            .is_some_and(|request| wanted.input_returned || wanted.input_request > request)
        {
            self.manual_return = None;
            if !self.retry_after_auth {
                self.switch_failed = false;
            }
        }
    }

    pub(super) fn input_session(
        &mut self,
        session: crate::lifecycle::InputSession,
    ) -> SessionEffect {
        use crate::lifecycle::{InputSession, RecoveryReason};
        match session {
            InputSession::Recovery(reason) => {
                self.switched = false;
                self.was_remote = false;
                self.local_entry = None;
                self.cycling = false;
                self.cycle_since = None;
                self.switch_failed = true;
                if reason == RecoveryReason::EmergencyKey {
                    let request = self.spec.input_request;
                    self.manual_return = Some(request);
                    self.retry_after_auth = false;
                    self.retry_after = None;
                    SessionEffect::ManualReturn(request)
                } else {
                    self.retry_after_auth = true;
                    SessionEffect::Recovering
                }
            }
            InputSession::Authenticated => {
                if !self.worker.input_authenticated || !self.worker.running() {
                    return SessionEffect::None;
                }
                self.restart_count = 0;
                self.retry_after = None;
                if self.manual_return.is_some() {
                    return SessionEffect::None;
                }
                if self.retry_after_auth {
                    self.switch_failed = false;
                    self.retry_after_auth = false;
                }
                if self.worker.switch_error.is_none() && !self.switch_failed {
                    SessionEffect::Recovered
                } else {
                    SessionEffect::None
                }
            }
        }
    }

    pub(super) fn new(spec: Spec, worker: Worker, manual: Option<u64>, restart_count: u8) -> Self {
        Self {
            spec,
            worker,
            switched: false,
            was_remote: false,
            cycling: false,
            cycle_since: None,
            coordinated_return: None,
            switch_failed: manual.is_some(),
            restart_requested: false,
            local_entry: None,
            manual_return: manual,
            retry_after_auth: false,
            retry_after: None,
            restart_count,
        }
    }

    pub(super) fn reconcile(&mut self, spec: &Spec, error: &mut Option<String>) {
        self.reconcile_intent(spec);
        self.reconcile_generation(spec);
        if self.spec.kind == Kind::Input && self.spec.routes != spec.routes {
            match self.worker.set_routes(&spec.routes) {
                Ok(()) => self.spec.routes = spec.routes.clone(),
                Err(cause) => *error = Some(cause.to_string()),
            }
        }
        self.spec.edge = spec.edge;
        self.reconcile_audio_mix(spec);
        self.reconcile_cursor(spec);
        self.spec.activate = spec.activate;
        self.spec.desired_remote = spec.desired_remote;
        self.spec.input_returned = spec.input_returned;
        self.spec.input_request = spec.input_request;
        self.place_cursor(spec);
        self.spec.entry = spec.entry;
        self.spec.display_entry = spec.display_entry;
        self.switch_or_return_input(spec, error);
        if let Some(level) = spec.native
            && self.worker.kind == Kind::AudioReceive
        {
            let _ = self.worker.set_output_level(level);
        }
    }

    fn reconcile_generation(&mut self, spec: &Spec) {
        if self.spec.generation != spec.generation {
            self.spec.generation = spec.generation;
            self.cycling = false;
            self.cycle_since = None;
            if self
                .manual_return
                .is_none_or(|request| spec.input_returned || spec.input_request > request)
            {
                self.switch_failed = false;
                self.manual_return = None;
                self.retry_after_auth = false;
            }
            // A new activation may retry a rejected switch, but must not
            // toggle an already active destination back to the source.
            self.switched = spec.switched_after_generation(self.worker.input_status, self.switched);
        }
    }

    fn reconcile_audio_mix(&mut self, spec: &Spec) {
        if matches!(spec.kind, Kind::AudioReceive | Kind::MicrophoneReceive)
            && self.spec.args != spec.args
        {
            if let Some(volume) = mix_volume(spec) {
                let _ = self.worker.command(&format!("volume {volume}"));
            }
            if spec.kind == Kind::AudioReceive {
                let _ = self
                    .worker
                    .command(if spec.args.iter().any(|arg| arg == "--mute") {
                        "mute"
                    } else {
                        "unmute"
                    });
            }
            self.spec.args = spec.args.clone();
        }
    }

    fn reconcile_cursor(&mut self, spec: &Spec) {
        if self.spec.cursor != spec.cursor {
            let _ = self.worker.command(if spec.cursor {
                "remote-cursor on"
            } else {
                "remote-cursor off"
            });
            self.spec.cursor = spec.cursor;
        }
    }

    fn place_cursor(&mut self, spec: &Spec) {
        if self.local_entry != Some(spec.generation)
            && self.coordinated_return.is_none()
            && spec.input_host()
            && self.worker.input_authenticated
            && let Some(entry) = spec.display_entry
            && (!spec.desired_remote || self.switched)
            && self.worker.input_status
                == Some(if spec.desired_remote {
                    InputStatus::Peer
                } else {
                    InputStatus::Here
                })
            && self.worker.enter_display(spec.generation, entry).is_ok()
        {
            self.local_entry = Some(spec.generation);
        }
        if !spec.desired_remote
            && spec.edge
            && spec.display_entry.is_none()
            && self.local_entry != Some(spec.generation)
            && self.worker.input_status == Some(InputStatus::Here)
            && spec.input_host()
            && self.worker.input_authenticated
            && let Some(position) = spec.entry
            && self
                .worker
                .command(&format!("enter-edge {position}"))
                .is_ok()
        {
            self.local_entry = Some(spec.generation);
        }
    }

    fn switch_or_return_input(&mut self, spec: &Spec, error: &mut Option<String>) {
        if spec.input_host()
            && spec.activate
            && self.coordinated_return.is_none()
            && !self.switched
            && !self.switch_failed
            && self.worker.input_authenticated
            && self.worker.input_status == Some(InputStatus::Here)
        {
            if let Err(cause) = self
                .worker
                .switch_display(spec.generation, spec.display_entry)
            {
                *error = Some(cause.to_string());
                self.switch_failed = true;
            } else {
                self.switched = true;
                self.local_entry = Some(spec.generation);
            }
        }
        if spec.return_host_input(self.switched) && self.coordinated_return.is_none() {
            match self.worker.return_input(spec.generation) {
                Ok(()) => self.coordinated_return = Some(spec.generation),
                Err(cause) => *error = Some(cause.to_string()),
            }
            self.switched = false;
            self.was_remote = false;
        }
    }
}

fn mix_volume(spec: &Spec) -> Option<&str> {
    spec.args
        .windows(2)
        .find(|args| args[0] == "--volume")
        .map(|args| args[1].as_str())
}
