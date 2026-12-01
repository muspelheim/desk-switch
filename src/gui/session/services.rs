//! Keeps legacy device workers consistent with the agreed routing plan.

mod audio;
mod input;

use crate::{
    gui::{
        Desktop, QueryKind,
        worker::{Kind, Worker},
    },
    workspace::{self, Node, Plan},
};
use std::net::SocketAddr;

fn worker_endpoint(mut address: SocketAddr, port: u16, listen: bool) -> SocketAddr {
    address.set_port(port);
    if listen {
        address.set_ip(if address.is_ipv4() {
            std::net::Ipv4Addr::UNSPECIFIED.into()
        } else {
            std::net::Ipv6Addr::UNSPECIFIED.into()
        });
    }
    address
}

impl Desktop {
    pub(in crate::gui::session) fn stop_pair_workers(&mut self) {
        for worker in [
            &mut self.input,
            &mut self.monitor,
            &mut self.audio,
            &mut self.microphone,
        ]
        .into_iter()
        .flatten()
        {
            worker.stop();
        }
    }

    pub(in crate::gui::session) fn reconcile_services(&mut self) {
        if self.quitting
            || self.local_update.installing()
            || self.paired_update.as_ref().is_some_and(|u| u.handed_off)
            || !self.prefs.discovery
            || self.pair.monitor_setup_pending
            || self
                .query
                .as_ref()
                .is_some_and(|(kind, _)| matches!(kind, QueryKind::Monitors))
        {
            return;
        }
        let Some(plan) = self.pair.plan.clone() else {
            return;
        };
        let Some(remote) = self.pair.remote.clone() else {
            return;
        };
        if crate::compatibility::Version::current()
            .require(remote.version.as_ref())
            .is_err()
        {
            self.stop_pair_workers();
            self.pair.active_plan = None;
            return;
        }
        let Some(address) = self.pair.remote_address else {
            return;
        };
        // A capability/role change first releases the previous input owner.
        // Nothing new starts until both machines acknowledge the same plan.
        if !self.pair.synced {
            if let Some(worker) = &mut self.monitor {
                worker.stop();
            }
            if let Some(active) = &self.pair.active_plan {
                if (active.input_source != plan.input_source
                    || active.keyboard_enabled != plan.keyboard_enabled
                    || active.mouse_enabled != plan.mouse_enabled
                    || active.monitor != plan.monitor
                    || active.edge != plan.edge
                    || active.purple_on_left != plan.purple_on_left)
                    && let Some(worker) = &mut self.input
                {
                    worker.stop();
                }
                if active.microphone_source != plan.microphone_source
                    && let Some(worker) = &mut self.microphone
                {
                    worker.stop();
                }
                if active.audio_output != plan.audio_output
                    && let Some(worker) = &mut self.audio
                {
                    worker.stop();
                }
            }
            return;
        }
        self.pair.active_plan = Some(plan.clone());
        self.reconcile_microphone(&plan, address);
        self.reconcile_input(&plan, address);
        self.reconcile_monitor(&plan, &remote, address);
        self.reconcile_audio(&plan, &remote, address);
    }

    fn reconcile_monitor(&mut self, plan: &Plan, remote: &Node, address: SocketAddr) {
        let args = if plan.input_source.is_none()
            && Plan::monitor_only_available(&self.local_node(), remote)
        {
            Plan::monitor_inputs(&self.local_node(), remote).map(|inputs| {
                let host = self.public_key < remote.key;
                let address = worker_endpoint(address, workspace::INPUT_PORT, !host);
                vec![
                    "monitor-service".to_owned(),
                    self.prefs.workspace.monitor.id.clone(),
                    format!("{:X}", inputs.host),
                    format!("{:X}", inputs.peer),
                    if host { "host" } else { "receiver" }.into(),
                    address.to_string(),
                ]
            })
        } else {
            None
        };
        let profile = args
            .as_ref()
            .map(|args| format!("{args:?}"))
            .unwrap_or_default();
        if profile != self.pair.monitor_profile {
            if let Some(worker) = &mut self.monitor {
                worker.stop();
            }
            self.pair.monitor_profile = profile;
            self.pair.monitor_failed = false;
        }
        // Input shutdown includes serialized video recovery. Never open a
        // second DDC writer while it is still running or releasing devices.
        if !self.input_running()
            && !self.monitor_running()
            && !self.pair.monitor_failed
            && self.query.is_none()
            && let Some(args) = args
        {
            match Worker::start(Kind::Monitor, &args, &self.dir, &self.ctx) {
                Ok(mut worker) => {
                    worker.monitoring = true;
                    self.pair.monitor_input = None;
                    self.monitor = Some(worker);
                }
                Err(error) => {
                    self.pair.monitor_failed = true;
                    self.notice = Some((format!("{error:#}"), true));
                }
            }
        }
    }
}
