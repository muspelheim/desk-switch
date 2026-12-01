//! Runs discovery and the authenticated legacy pairing lifecycle.

use super::RECONNECT_GRACE;
use crate::{
    config, discovery,
    gui::{Action, Desktop, Page},
    workspace::{
        self,
        hardware::Probe,
        net::{Event, Service},
    },
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{
    net::SocketAddr,
    time::{Duration, Instant},
};

/// Leave time for discovery and the last settings-channel dial before retrying.
const AUTO_CONNECT_INTERVAL: Duration = Duration::from_secs(4);
const MIN_AUTO_CONNECT_WAKE: Duration = Duration::from_millis(100);

impl Desktop {
    pub(in crate::gui) fn availability_changed(&mut self, ctx: &egui::Context) {
        self.pair.auto_suspended = false;
        if let Err(error) = self.prefs.save(&self.dir) {
            self.notice = Some((error.to_string(), true));
        }
        if !self.prefs.discovery {
            self.stop_pair();
        }
        self.sync_pair(ctx);
    }

    pub(in crate::gui) fn stop_pair(&mut self) {
        if let Some(service) = &self.pair.service {
            service.disconnect();
        }
        self.pair.service.take();
        self.pair.probe.take();
        self.discovery.take();
        self.discovered.clear();
        self.pair.remote = None;
        self.pair.plan = None;
        self.pair.active_plan = None;
        self.pair.reconnect.restored();
        self.pair.synced = false;
        self.pair.monitor_input = None;
        self.pair.request = None;
        self.pair.outgoing = None;
        self.pair.busy = false;
        self.pair.waiting_since = None;
        self.pair.scanned = false;
        self.pair.input_profile.clear();
        self.pair.monitor_profile.clear();
        self.pair.monitor_setup_pending = false;
        self.pair.audio_profile.clear();
        self.stop_pair_workers();
    }

    fn sync_pair(&mut self, ctx: &egui::Context) {
        #[cfg(debug_assertions)]
        if self.preview.is_some() {
            return;
        }
        if !self.prefs.discovery
            || self.quitting
            || self.local_update.installing()
            || self.paired_update.as_ref().is_some_and(|u| u.handed_off)
        {
            return;
        }
        if self.pair.service.is_none() && self.discovery_error.is_none() {
            let result: Result<()> = (|| {
                let identity = if self.dir.join("identity").exists() {
                    config::load_identity(&self.dir)?
                } else {
                    config::create_identity(&self.dir)?
                };
                self.public_key = config::hex(&identity.public);
                self.pair.service = Some(Service::start(
                    self.dir.clone(),
                    self.local_node(),
                    workspace::PORT,
                    ctx.clone(),
                )?);
                self.pair.probe = Some(Probe::start(ctx.clone())?);
                Ok(())
            })();
            if let Err(error) = result {
                self.stop_pair();
                self.discovery_error = Some(format!("{error:#}"));
            }
        }
        if let Some(service) = &self.pair.service
            && self.discovery.is_none()
            && self.discovery_error.is_none()
        {
            match discovery::Discovery::start(
                &discovery::computer_name(),
                &self.public_key,
                service.port,
                ctx.clone(),
                #[cfg(feature = "android-remote")]
                self.mobile.available(),
                #[cfg(feature = "android-remote")]
                self.mobile.advertised_workspace(),
            ) {
                Ok(discovery) => self.discovery = Some(discovery),
                Err(error) => self.discovery_error = Some(format!("{error:#}")),
            }
        }
    }

    pub(in crate::gui) fn tick_pair(&mut self, ctx: &egui::Context) {
        self.tick_group(ctx);
        if self.group.service.is_some() || self.group.preview {
            return;
        }
        self.sync_pair(ctx);
        self.poll_pair_hardware();
        self.poll_discovery();
        self.poll_pair_events(ctx);
        let node = self.refresh_pair_plan();
        self.expire_pair_routes();
        if let Some(service) = &self.pair.service {
            service.publish(node);
        }
        self.maintain_auto_connect(ctx);
        self.reconcile_services();
    }

    fn poll_discovery(&mut self) {
        let discovery_events = self
            .discovery
            .as_ref()
            .map(|d| d.poll().collect::<Vec<_>>())
            .unwrap_or_default();
        for event in discovery_events {
            match event {
                discovery::Event::Found(peer)
                    if self.discovered.len() < 32 || self.discovered.contains_key(&peer.id) =>
                {
                    self.discovered.insert(peer.id.clone(), peer);
                }
                discovery::Event::Removed(id) => {
                    self.discovered.remove(&id);
                }
                discovery::Event::Error(error) => self.discovery_error = Some(error),
                _ => {}
            }
        }
    }

    fn poll_pair_events(&mut self, ctx: &egui::Context) {
        let events = self
            .pair
            .service
            .as_ref()
            .map(|s| s.poll().collect::<Vec<_>>())
            .unwrap_or_default();
        for event in events {
            match event {
                Event::Request(request) => {
                    self.page = Page::Overview;
                    self.pair.busy = true;
                    self.pair.request = Some(request);
                    self.pair.waiting_since = Some(Instant::now());
                    self.pair.status = String::new();
                    self.action(Action::Show, ctx);
                }
                Event::Pairing(request) => {
                    self.pair.busy = true;
                    self.pair.outgoing = Some(request);
                    self.pair.waiting_since.get_or_insert_with(Instant::now);
                }
                Event::Connected { key, name, address } => {
                    self.peer_key = key;
                    self.prefs.workspace.peer_name = name;
                    self.prefs.workspace.last_address = address.to_string();
                    self.pair.connection_restored(address);
                    self.retry_updates_for(&self.peer_key);
                    let _ = self.prefs.save(&self.dir);
                }
                Event::State(remote) => {
                    self.pair.status.clear();
                    if self.prefs.workspace.shared.merge(&remote.shared) {
                        let _ = self.prefs.save(&self.dir);
                    }
                    self.pair.remote = Some(*remote);
                    self.apply_input_monitor_requirement();
                }
                Event::Update(message) => {
                    self.receive_update_from(&self.peer_key.clone(), message, ctx)
                }
                Event::UpdateSent(message) => {
                    self.sent_update_to(&self.peer_key.clone(), &message, ctx)
                }
                Event::Management(message) => self.receive_management(message, ctx),
                Event::Forgotten => self.apply_forget(),
                Event::Closed(error) => {
                    self.pair.connection_lost(error, Instant::now());
                }
            }
        }
    }

    fn expire_pair_routes(&mut self) {
        if self.pair.synced {
            self.pair.reconnect.restored();
        } else if self.pair.reconnect.expired(Instant::now()) {
            self.stop_pair_workers();
            self.pair.active_plan = None;
        }
    }

    fn maintain_auto_connect(&mut self, ctx: &egui::Context) {
        if self.prefs.auto_connect
            && !self.pair.auto_suspended
            && self.pair.remote.is_none()
            && !self.pair.busy
            && !self.peer_key.is_empty()
            && self
                .pair
                .last_dial
                .is_none_or(|time| time.elapsed() > AUTO_CONNECT_INTERVAL)
        {
            let found = self
                .discovered
                .values()
                .find(|p| p.public_key.as_ref() == Some(&self.peer_key))
                .cloned();
            if let Some(peer) = found.filter(discovery::Peer::manageable) {
                self.link_peer(&peer);
            } else if let Ok(address) = self.prefs.workspace.last_address.parse::<SocketAddr>()
                && let Some(service) = &self.pair.service
            {
                self.pair.last_dial = Some(Instant::now());
                if service.dial(vec![address], self.peer_key.clone()).is_ok() {
                    self.pair.busy = true;
                    self.pair.waiting_since = Some(Instant::now());
                }
            }
        }
        if self.prefs.discovery
            && self.prefs.auto_connect
            && !self.pair.auto_suspended
            && self.pair.remote.is_none()
            && !self.pair.busy
            && !self.peer_key.is_empty()
            && self.pair.service.is_some()
            && let Some(since) = self.pair.last_dial
        {
            ctx.request_repaint_after(
                AUTO_CONNECT_INTERVAL
                    .saturating_sub(since.elapsed())
                    .max(MIN_AUTO_CONNECT_WAKE),
            );
        }
        if let Some(since) = self.pair.reconnect.0 {
            let remaining = RECONNECT_GRACE.saturating_sub(since.elapsed());
            if !remaining.is_zero() {
                ctx.request_repaint_after(remaining);
            }
        }
    }

    pub(in crate::gui) fn link_peer(&mut self, peer: &discovery::Peer) {
        self.pair.auto_suspended = false;
        let result: Result<()> = (|| {
            ensure!(
                peer.manageable(),
                "Install a version with remote management on both PCs once to manage future updates from either computer."
            );
            let service = self
                .pair
                .service
                .as_ref()
                .context("Включите доступность в сети")?;
            let addresses = peer
                .addresses
                .iter()
                .map(|address| {
                    let mut address = *address;
                    address.set_port(peer.control_port.unwrap());
                    address
                })
                .collect();
            service.dial(addresses, peer.public_key.clone().unwrap())?;
            Ok(())
        })();
        self.pair.last_dial = Some(Instant::now());
        match result {
            Ok(()) => {
                self.pair.busy = true;
                self.pair.waiting_since = Some(Instant::now());
                self.pair.status = "Запрос отправлен. Подтвердите связь на другом ПК.".into();
            }
            Err(e) => self.pair.status = format!("{e:#}"),
        }
    }

    pub(in crate::gui) fn link_address(&mut self) {
        self.pair.auto_suspended = false;
        let result: Result<()> = (|| {
            let address = workspace::devices::peer_address(&self.prefs.workspace.manual_address)?;
            self.pair
                .service
                .as_ref()
                .context("Turn on network availability on both PCs")?
                .dial_address(address)?;
            self.prefs.save(&self.dir)?;
            Ok(())
        })();
        self.pair.last_dial = Some(Instant::now());
        match result {
            Ok(()) => {
                self.pair.busy = true;
                self.pair.waiting_since = Some(Instant::now());
                self.pair.status = "Запрос отправлен. Подтвердите связь на другом ПК.".into();
            }
            Err(error) => self.pair.status = format!("{error:#}"),
        }
    }

    pub(in crate::gui) fn cancel_pairing(&mut self, ctx: &egui::Context) {
        self.stop_pair();
        self.pair.last_dial = Some(Instant::now());
        self.pair.auto_suspended = true;
        self.pair.status = "Connection cancelled".into();
        self.sync_pair(ctx);
    }

    pub(in crate::gui) fn approve_pair(&mut self, accept: bool) {
        if let Some(request) = self.pair.request.take()
            && let Some(service) = &self.pair.service
        {
            service.approve(&request.key, accept);
        }
    }

    pub(in crate::gui) fn forget_pair(&mut self) {
        if let Some(service) = &self.pair.service
            && self.pair.remote.is_some()
        {
            match service.forget() {
                Ok(()) => self.pair.status = "Разрываем пару…".into(),
                Err(error) => self.notice = Some((error.to_string(), true)),
            }
            return;
        }
        self.apply_forget();
    }

    fn apply_forget(&mut self) {
        self.stop_pair();
        self.pair.last_remote = None;
        self.paired_update = None;
        self.remote_updates.remove(&self.peer_key);
        let result: Result<()> = (|| {
            if self.dir.join("peer").exists() {
                std::fs::remove_file(self.dir.join("peer"))?;
            }
            self.peer_key.clear();
            self.prefs.workspace.peer_name.clear();
            self.prefs.workspace.last_address.clear();
            self.prefs.workspace.shared = workspace::Shared::default();
            self.prefs.save(&self.dir)
        })();
        self.message(
            result,
            "Пара разорвана. Для новой связи потребуется подтверждение.",
        );
    }
}
