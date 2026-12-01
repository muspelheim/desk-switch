//! Routes authorized actions and dispatches messages from established peers.

use super::{Control, validation::validate_rpc_data};
use crate::{
    group::{
        consensus::Engine,
        model,
        net::{
            Action, Event,
            connection::{canonical_address, dial},
            links::send,
            protocol::{Intent, Packet, clipboard_data},
        },
    },
    workspace,
};
use anyhow::{Context, Result, bail, ensure};

const MAX_QUEUED: usize = 128;

impl Control {
    pub(super) fn user_error(&self, source: &str, error: anyhow::Error) {
        let text = workspace::management::status_text(format!("{error:#}"), 1024);
        if source == self.own {
            self.notify.event(Event::Error(text));
        } else {
            let _ = send(&self.links, source, Packet::Error(text));
        }
    }

    fn queue_global(&mut self, source: &str, action: Action) -> Result<()> {
        ensure!(
            self.leader_ready(),
            "Connect a majority of saved computers to change shared settings"
        );
        ensure!(
            self.actions.len() < MAX_QUEUED,
            "Workspace settings queue is busy"
        );
        self.actions.push_back((source.to_owned(), action));
        Ok(())
    }

    pub(super) fn action(&mut self, source: &str, action: Action) -> Result<()> {
        ensure!(
            self.canonical.members.contains_key(source),
            "Unknown workspace member"
        );
        if let Action::Invite { address, key } = &action {
            if !key.is_empty() {
                model::valid_key(key)?;
            }
            if (!key.is_empty() && self.trusted().contains(key))
                || (key.is_empty() && !self.leader_ready() && self.canonical.members.len() > 1)
            {
                let expected = key.clone();
                let address = canonical_address(*address);
                ensure!(
                    address.port() != 0
                        && !address.ip().is_unspecified()
                        && !address.ip().is_multicast(),
                    "Invalid saved computer address"
                );
                if !expected.is_empty() && !self.links.contains_key(&expected) {
                    self.last_reconnect.remove(&expected);
                    // Keep an explicit endpoint even when an earlier cached
                    // dial currently holds this peer's single-flight permit.
                    // The next retry still authenticates the saved identity.
                    self.locations.insert(expected.clone(), address);
                    self.save_locations()?;
                    self.state_dirty = true;
                }
                dial(
                    &self.identity,
                    &self.local,
                    &self.handshake(),
                    (address, expected),
                    Intent::Mesh,
                    self.internal.clone(),
                    None,
                );
                self.connected_once = true;
                return Ok(());
            }
        }
        let global = !matches!(
            &action,
            Action::Manage { .. }
                | Action::Update { .. }
                | Action::Clipboard { .. }
                | Action::Invite { .. }
        );
        if global {
            if self.leader_ready() {
                return self.queue_global(source, action);
            }
            let leader = self
                .engine
                .as_ref()
                .and_then(Engine::leader)
                .context("Connect a majority of saved computers to change shared settings")?;
            ensure!(
                source == self.own,
                "This computer is not the active workspace coordinator"
            );
            ensure!(
                self.last_coordination
                    .as_ref()
                    .is_some_and(|status| status.writable),
                "Connect a majority of saved computers to change shared settings"
            );
            return send(&self.links, leader, Packet::Action(action));
        }
        if matches!(&action, Action::Invite { .. }) && !self.leader_ready() {
            ensure!(
                source == self.own,
                "The workspace coordinator is reconnecting"
            );
            let leader =
                self.engine.as_ref().and_then(Engine::leader).context(
                    "Connect a majority of saved computers before adding another computer",
                )?;
            return send(&self.links, leader, Packet::Action(action));
        }
        let update = if let Action::Update { target, message } = &action {
            self.receipts.permit(target, message)?;
            Some((target.clone(), message.clone()))
        } else {
            None
        };
        self.deliver_local(source, action)?;
        if let Some((target, message)) = update {
            if target == self.own {
                self.notify.event(Event::UpdateSent { target, message });
            } else {
                self.receipts.remember(target, message);
            }
        }
        Ok(())
    }

    pub(super) fn packet(&mut self, key: &str, packet: Packet) -> Result<()> {
        match packet {
            Packet::Ping => {}
            Packet::PairingPrompt(request) => {
                ensure!(
                    self.canonical.members.contains_key(key)
                        && self.engine.as_ref().and_then(Engine::leader) == Some(key),
                    "Invalid workspace invitation sender"
                );
                ensure!(
                    request.name.len() <= 256
                        && !request.name.chars().any(char::is_control)
                        && request.code.len() <= 32
                        && !request.code.chars().any(char::is_control),
                    "Invalid workspace invitation"
                );
                self.notify.event(Event::Request(request));
            }
            Packet::PairingExpired(id) => {
                if self.canonical.members.contains_key(key) {
                    self.notify.event(Event::RequestExpired(id));
                }
            }
            Packet::Bootstrap(image) => self.bootstrap(key, *image)?,
            Packet::Consensus(rpc) => {
                ensure!(self.trusted().contains(key), "Unknown consensus sender");
                let now = self.now();
                validate_rpc_data(
                    self.engine
                        .as_ref()
                        .context("Wait for the workspace membership to initialize")?,
                    &rpc,
                )?;
                let result = self
                    .engine
                    .as_mut()
                    .context("Wait for the workspace membership to initialize")?
                    .receive(key, rpc, now);
                self.effects(result)?;
            }
            Packet::Observation(member) => {
                ensure!(member.node.key == key, "Computer identity mismatch");
                self.remember(*member)?;
            }
            Packet::Directory(directory) => {
                if !self.canonical.members.contains_key(key) {
                    return Ok(());
                }
                let mut changed = false;
                for (peer, address) in directory {
                    if peer == self.own
                        || !self.canonical.members.contains_key(&peer)
                        || self.links.contains_key(&peer)
                    {
                        continue;
                    }
                    ensure!(
                        address.port() != 0
                            && !address.ip().is_unspecified()
                            && !address.ip().is_multicast(),
                        "Invalid saved computer address"
                    );
                    let address = canonical_address(address);
                    changed |= self.locations.insert(peer, address) != Some(address);
                }
                if changed {
                    self.state_dirty = true;
                    self.save_locations()?;
                    self.dial_saved();
                }
            }
            Packet::Node(node, native, ready) => {
                // Retained as a bounded telemetry compatibility/test path. It
                // cannot carry global readiness or an authoritative snapshot.
                let mut checked = self.visible.clone();
                checked.update_node(key, *node.clone(), native, ready)?;
                let mut member = checked
                    .members
                    .get(key)
                    .context("Unknown computer")?
                    .clone();
                member.node = *node;
                self.remember(member)?;
            }
            Packet::Action(action) => self.action(key, action)?,
            Packet::Management {
                source,
                target,
                message,
            } => {
                ensure!(
                    source == key && target == self.own && self.canonical.members.contains_key(key),
                    "Invalid management sender"
                );
                message.validate()?;
                self.notify.event(Event::Management { source, message });
            }
            Packet::Update {
                source,
                target,
                message,
            } => {
                ensure!(
                    source == key && target == self.own && self.canonical.members.contains_key(key),
                    "Invalid update sender"
                );
                message.validate()?;
                send(
                    &self.links,
                    key,
                    Packet::UpdateAck {
                        source: self.own.clone(),
                        target: source.clone(),
                        message: message.clone(),
                    },
                )?;
                self.notify.event(Event::Update { source, message });
            }
            Packet::UpdateAck {
                source,
                target,
                message,
            } => {
                ensure!(
                    source == key && target == self.own,
                    "Invalid update acknowledgement"
                );
                message.validate()?;
                if self.receipts.confirm(key, &message) {
                    self.notify.event(Event::UpdateSent {
                        target: key.to_owned(),
                        message,
                    });
                }
            }
            Packet::Clipboard {
                source,
                mime,
                bytes,
                digest,
            } => {
                ensure!(
                    source == key && self.canonical.members.contains_key(key),
                    "Invalid clipboard sender"
                );
                ensure!(
                    self.visible.settings.clipboard_enabled,
                    "Shared clipboard is off"
                );
                clipboard_data(&mime, &bytes, &digest)?;
                self.notify.event(Event::Clipboard {
                    source,
                    mime,
                    bytes,
                    digest,
                });
            }
            Packet::Error(error) => {
                ensure!(
                    error.len() <= 1024 && !error.chars().any(char::is_control),
                    "Invalid peer error"
                );
                self.notify.event(Event::Error(error));
            }
            Packet::State(_) => {
                bail!("A direct workspace snapshot cannot replace majority-committed settings")
            }
            _ => bail!("Unexpected workspace message"),
        }
        Ok(())
    }
}
