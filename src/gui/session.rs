//! Keeps state for a legacy two-computer session.

mod connection;
mod devices;
mod node;
mod plan;
mod services;

use crate::workspace::{
    self, Hardware, Node, Plan,
    hardware::Probe,
    net::{Request, Service},
};
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Pair {
    pub(super) service: Option<Service>,
    probe: Option<Probe>,
    pub remote: Option<Node>,
    pub last_remote: Option<Node>,
    pub hardware: Hardware,
    pub(super) inputs: Vec<workspace::hardware::InputEndpoint>,
    pub devices: workspace::devices::Inventory,
    pub microphone_failed: bool,
    microphone_profile: String,
    microphone_capture: Option<String>,
    microphone_choice: Option<String>,
    pub plan: Option<Plan>,
    active_plan: Option<Plan>,
    pub synced: bool,
    pub request: Option<Request>,
    pub outgoing: Option<Request>,
    pub busy: bool,
    auto_suspended: bool,
    pub waiting_since: Option<Instant>,
    pub status: String,
    remote_address: Option<SocketAddr>,
    last_dial: Option<Instant>,
    reconnect: Reconnect,
    input_profile: String,
    monitor_profile: String,
    monitor_setup_pending: bool,
    audio_profile: String,
    pub input_failed: bool,
    pub monitor_failed: bool,
    pub audio_failed: bool,
    #[cfg(target_os = "linux")]
    pub input_access_attempts: std::collections::BTreeSet<String>,
    pub(super) scanned: bool,
    pub monitor_input: Option<u16>,
}

// The data services have their own authenticated reconnects and a short input
// lease. Losing the settings channel must not destroy their OS permission.
const RECONNECT_GRACE: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Reconnect(Option<Instant>);

impl Reconnect {
    fn lost(&mut self, now: Instant) {
        self.0.get_or_insert(now);
    }
    fn restored(&mut self) {
        self.0 = None;
    }
    fn expired(&self, now: Instant) -> bool {
        self.0
            .is_some_and(|since| now.duration_since(since) >= RECONNECT_GRACE)
    }
}

impl Pair {
    fn selected_input_endpoints<'a>(
        &'a self,
        choices: &'a workspace::devices::Choices,
    ) -> impl Iterator<Item = &'a workspace::hardware::InputEndpoint> + 'a {
        self.inputs.iter().filter(move |device| {
            device.keyboard
                && choices
                    .keyboard
                    .as_ref()
                    .is_none_or(|id| id == &device.info.id)
                || device.mouse
                    && choices
                        .mouse
                        .as_ref()
                        .is_none_or(|id| id == &device.info.id)
        })
    }

    fn connection_restored(&mut self, address: SocketAddr) {
        self.remote_address = Some(address);
        self.request = None;
        self.outgoing = None;
        self.busy = false;
        self.waiting_since = None;
        self.status.clear();
        // Device failures, refused consent and service profiles survive a
        // settings reconnect. Only Retry or a changed device plan resets them.
    }

    fn connection_lost(&mut self, error: String, now: Instant) {
        if let Some(remote) = self.remote.take() {
            self.last_remote = Some(remote);
        }
        self.plan = None;
        self.reconnect.lost(now);
        self.synced = false;
        self.monitor_input = None;
        self.request = None;
        self.outgoing = None;
        self.busy = false;
        self.waiting_since = None;
        self.status = error;
        self.last_dial = Some(now);
    }
}

#[cfg(test)]
mod reconnect_tests {
    use super::{Pair, RECONNECT_GRACE, Reconnect};
    use std::time::{Duration, Instant};

    #[test]
    fn settings_reconnect_does_not_retry_denied_devices_or_invalidate_running_profiles() {
        let mut pair = Pair {
            input_failed: true,
            audio_failed: true,
            microphone_failed: true,
            input_profile: "approved-input-session".into(),
            audio_profile: "running-audio".into(),
            microphone_profile: "denied-microphone".into(),
            ..Default::default()
        };
        #[cfg(target_os = "linux")]
        pair.input_access_attempts
            .insert("already-denied-selection".into());
        pair.connection_lost("temporary disconnect".into(), Instant::now());
        pair.connection_restored("127.0.0.1:45878".parse().unwrap());
        assert!(pair.input_failed && pair.audio_failed && pair.microphone_failed);
        assert_eq!(pair.input_profile, "approved-input-session");
        assert_eq!(pair.audio_profile, "running-audio");
        assert_eq!(pair.microphone_profile, "denied-microphone");
        #[cfg(target_os = "linux")]
        assert!(
            pair.input_access_attempts
                .contains("already-denied-selection")
        );
    }

    #[test]
    fn reconnect_retains_permission_until_grace_expires_without_extending_on_dial_failures() {
        let now = Instant::now();
        let mut reconnect = Reconnect::default();
        assert!(!reconnect.expired(now));
        reconnect.lost(now);
        assert!(!reconnect.expired(now + Duration::from_secs(6)));
        reconnect.lost(now + Duration::from_secs(16));
        assert!(reconnect.expired(now + RECONNECT_GRACE));
        reconnect.restored();
        assert!(!reconnect.expired(now + Duration::from_secs(60)));
    }
}
