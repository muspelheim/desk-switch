//! Runs the workspace services and applies their events to desktop state.

use super::{Coordination, Group};
use crate::{
    config,
    group::{
        model::{self, Member, Workspace},
        net::{Event, Service},
    },
    gui::{Action as WindowAction, Desktop, Page},
    i18n::tr,
    workspace::{self, Shared},
};
use eframe::egui;
use std::net::SocketAddr;

impl Desktop {
    pub(in crate::gui) fn tick_group(&mut self, ctx: &egui::Context) {
        if self.quitting {
            self.resources.take();
        }
        if self.group.preview || self.group.removed {
            return;
        }
        self.start_group_if_needed(ctx);
        self.poll_group_hardware();
        self.poll_group_discovery(ctx);
        if !self.handle_group_events(ctx) {
            return;
        }
        self.expire_group_invite(ctx);
        self.tick_group_compat(ctx);
        self.tick_group_routes(ctx);
        let mut node = self.local_node();
        self.group.data.report(&mut node);
        self.group.report_network(&mut node);
        self.report_group_monitor_history(&mut node);
        #[cfg(feature = "android-remote")]
        self.mobile.annotate(&mut node);
        node.monitor_error = self.group.monitor_error.clone();
        if self.group.last_node.as_ref() != Some(&node)
            || self.group.last_volume != self.group.data.volume
            || self.group.last_ready != self.group.input_ready
        {
            if let Some(service) = &self.group.service {
                service.publish(node.clone(), self.group.data.volume, self.group.input_ready);
            }
            self.group.last_node = Some(node);
            self.group.last_volume = self.group.data.volume;
            self.group.last_ready = self.group.input_ready;
        }
        if self.quitting {
            self.group.data.stop();
        }
    }

    fn start_group_if_needed(&mut self, ctx: &egui::Context) {
        if self.group.service.is_none() && !self.quitting && self.discovery_error.is_none() {
            let result = (|| {
                if !self.dir.join("identity").exists() {
                    config::create_identity(&self.dir)?;
                }
                self.public_key = config::hex(&config::load_identity(&self.dir)?.public);
                let local = Member {
                    node: self.local_node(),
                    address: SocketAddr::from(([127, 0, 0, 1], model::PORT)),
                    online: true,
                    native_output: None,
                    preferences: Default::default(),
                    input_ready: 0,
                };
                self.group.service = Some(Service::start(
                    self.dir.clone(),
                    local,
                    model::PORT,
                    ctx.clone(),
                )?);
                self.group.probe = Some(workspace::hardware::Probe::start(ctx.clone())?);
                self.group.clipboard =
                    Some(crate::group::clipboard::Clipboard::start(ctx.clone())?);
                self.start_file_transfers(ctx);
                self.prefs.discovery = true;
                Ok::<_, anyhow::Error>(())
            })();
            if let Err(error) = result {
                self.discovery_error = Some(format!("{error:#}"));
            }
        }
    }

    fn poll_group_hardware(&mut self) {
        if let Some(snapshot) = self
            .group
            .probe
            .as_ref()
            .and_then(workspace::hardware::Probe::poll)
        {
            self.pair.scanned = snapshot.hardware.known;
            self.pair.hardware = snapshot.hardware;
            self.pair.inputs = snapshot.inputs;
            self.pair.devices = snapshot.devices;
            self.monitors = snapshot.displays;
            if let Some(error) = snapshot.error {
                self.notice = Some((error, true));
            }
            if self.prefs.workspace.monitor.id.is_empty() && self.monitors.len() == 1 {
                let monitor = &self.monitors[0];
                self.prefs.workspace.monitor.id = monitor.id.clone();
                self.prefs.workspace.monitor.name = monitor.name.clone();
                self.prefs.workspace.monitor.fingerprint = monitor.fingerprint.clone();
            }
        }
    }

    fn poll_group_discovery(&mut self, ctx: &egui::Context) {
        if self.discovery.is_none() && self.group.service.is_some() && !self.quitting {
            match crate::discovery::Discovery::start(
                &crate::discovery::computer_name(),
                &self.public_key,
                workspace::PORT,
                ctx.clone(),
                #[cfg(feature = "android-remote")]
                self.mobile.available(),
                #[cfg(feature = "android-remote")]
                self.mobile.advertised_workspace(),
            ) {
                Ok(discovery) => self.discovery = Some(discovery),
                Err(error) => self.discovery_error = Some(error.to_string()),
            }
        }
        if let Some(discovery) = &self.discovery {
            for event in discovery.poll() {
                match event {
                    crate::discovery::Event::Found(peer) => {
                        self.discovered.insert(peer.id.clone(), peer);
                    }
                    crate::discovery::Event::Removed(id) => {
                        self.discovered.remove(&id);
                    }
                    crate::discovery::Event::Error(error) => self.discovery_error = Some(error),
                }
            }
        }
    }

    fn handle_group_events(&mut self, ctx: &egui::Context) -> bool {
        let events = self
            .group
            .service
            .as_ref()
            .map(Service::poll)
            .unwrap_or_default();
        for event in events {
            match event {
                Event::Coordination {
                    leader,
                    writable,
                    online,
                    quorum,
                } => {
                    self.group.coordination = Some(Coordination {
                        writable: writable && leader.is_some(),
                        online,
                        quorum,
                    });
                }
                Event::Removed => {
                    self.group.removed = true;
                    self.group.service.take();
                    self.group.file_transfer.take();
                    self.resources.take();
                    self.group.clipboard.take();
                    self.group.data.stop();
                    self.stop_pair();
                    self.page = Page::Application;
                    self.action(WindowAction::Show, ctx);
                    return false;
                }
                Event::Request(request) => {
                    self.page = Page::Overview;
                    self.group.add_open = false;
                    if self.group.requests.len() < 16 {
                        let timeout = crate::group::net::CONSENT_TIMEOUT;
                        self.group
                            .requests
                            .push_back((std::time::Instant::now() + timeout, request));
                        ctx.request_repaint_after_for(timeout, egui::ViewportId::ROOT);
                        self.action(WindowAction::Show, ctx);
                    }
                }
                Event::RequestExpired(id) => {
                    self.group.requests.retain(|(_, request)| request.id != id)
                }
                Event::Error(error) => {
                    self.group.log_network(error.clone());
                    if self.group.add_pending.take().is_some() {
                        self.group.add_result = Some((error.clone(), true));
                    }
                    self.notice = Some((error, true));
                }
                Event::Reconnecting { key, reason } => {
                    self.group.network_reconnecting.insert(key.clone());
                    let name = self
                        .group
                        .workspace
                        .as_ref()
                        .and_then(|state| state.members.get(&key))
                        .map(|member| member.node.name.as_str())
                        .unwrap_or(&key);
                    self.group.log_network(format!(
                        "Connection to {name} interrupted; reconnecting: {reason}"
                    ));
                }
                Event::IncompatibleWorkspace {
                    key,
                    address,
                    version,
                } => {
                    if self
                        .group
                        .add_pending
                        .as_ref()
                        .is_some_and(|pending| pending.matches(&key, address))
                    {
                        self.group.add_pending = None;
                        self.group.add_result = Some((
                            "Update both computers to compatible versions before connecting."
                                .into(),
                            true,
                        ));
                    }
                    if self
                        .group
                        .workspace
                        .as_ref()
                        .is_some_and(|state| state.members.contains_key(&key))
                    {
                        self.group.incompatible_workspaces.insert(key, version);
                    }
                }
                Event::State(state) => {
                    sync_shared_preferences(&mut self.prefs.workspace.shared, &state);
                    let reconnected = self.group.accept_state(*state, &self.public_key);
                    for key in reconnected {
                        self.retry_updates_for(&key);
                    }
                }
                Event::Management { source, message } => {
                    if let workspace::management::Message::Reply {
                        error: Some(error), ..
                    } = &message
                    {
                        self.notice = Some((error.clone(), true));
                    }
                    self.group.reply_target = Some(source);
                    self.receive_management(message, ctx);
                    self.group.reply_target = None;
                }
                Event::Update { source, message } => {
                    self.receive_update_from(&source, message, ctx)
                }
                Event::UpdateSent { target, message } => {
                    self.sent_update_to(&target, &message, ctx)
                }
                Event::Clipboard {
                    source,
                    mime,
                    bytes,
                    digest,
                } => {
                    if self.group.workspace.as_ref().is_some_and(|state| {
                        state.settings.clipboard_enabled
                            && !self.prefs.pause_local_sharing
                            && state.members.get(&source).is_some_and(Member::compatible)
                    }) && let Some(clipboard) = &self.group.clipboard
                    {
                        clipboard.receive(mime, bytes, digest);
                    }
                }
            }
        }
        true
    }
}

impl Group {
    fn accept_state(&mut self, state: Workspace, own: &str) -> Vec<String> {
        self.incompatible_workspaces
            .retain(|key, _| state.members.get(key).is_some_and(|member| !member.online));
        let restored = self
            .network_reconnecting
            .iter()
            .filter_map(|key| {
                state
                    .members
                    .get(key)
                    .filter(|member| member.online)
                    .map(|member| {
                        (
                            key.clone(),
                            format!("Connection to {} restored", member.node.name),
                        )
                    })
            })
            .collect::<Vec<_>>();
        for (key, message) in restored {
            self.network_reconnecting.remove(&key);
            self.log_network(message);
        }
        if let Some(pending) = &self.add_pending
            && let Some(member) = state.members.values().find(|member| {
                member.online
                    && member.node.key != own
                    && pending.matches(&member.node.key, member.address)
            })
        {
            self.add_result = Some((format!("{}: {}", tr("Connected"), member.node.name), false));
            self.add_pending = None;
        }
        let reconnected = state
            .members
            .iter()
            .filter(|(key, member)| {
                member.online
                    && *key != own
                    && self
                        .workspace
                        .as_ref()
                        .and_then(|old| old.members.get(*key))
                        .is_none_or(|old| !old.online)
            })
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        self.workspace = Some(state);
        reconnected
    }
}

fn sync_shared_preferences(shared: &mut Shared, state: &Workspace) {
    shared.input = state.settings.input.clone();
    shared.audio = state.settings.audio.clone();
    shared.audio_enabled = state.settings.audio_enabled;
    shared.microphone_enabled = state.settings.microphone_enabled;
    shared.microphone = state.settings.microphone.clone();
    shared.microphone_binding = state.settings.microphone_binding.clone();
    shared.keyboard_enabled = state.settings.keyboard_enabled;
    shared.mouse_enabled = state.settings.mouse_enabled;
    shared.monitor_enabled = state.settings.monitor_enabled;
    shared.devices = state
        .members
        .iter()
        .map(|(key, member)| (key.clone(), member.preferences.devices.clone()))
        .collect();
    let audio_source = state.plan().audio;
    shared.audio_levels = state
        .members
        .iter()
        .map(|(key, member)| {
            (
                key.clone(),
                if audio_source.as_ref() == Some(key) {
                    member
                        .native_output
                        .or(member.preferences.output)
                        .unwrap_or_default()
                } else {
                    member.preferences.audio
                },
            )
        })
        .collect();
}
