//! Publishes peer observations and maintains the current, reconnectable links.

use super::Control;
use crate::group::{
    model::Member,
    net::{
        Event,
        connection::{WorkspaceProtocolMismatch, closure_event, dial},
        protocol::{Intent, Packet},
    },
};
use anyhow::{Result, ensure};
use std::{collections::BTreeMap, sync::Arc};

impl Control {
    pub(super) fn directory(&mut self) {
        if !self.canonical.members.contains_key(&self.own) {
            return;
        }
        let locations: BTreeMap<_, _> = self
            .canonical
            .members
            .iter()
            .filter(|(key, _)| *key == &self.own || self.links.contains_key(*key))
            .map(|(key, member)| {
                (
                    key.clone(),
                    self.locations.get(key).copied().unwrap_or(member.address),
                )
            })
            .collect();
        let changed = self.directory_snapshot != locations;
        if changed {
            self.directory_snapshot = locations;
        }
        for (key, link) in &mut self.links.active {
            if changed {
                link.directory_queued = false;
            }
            // Retry on the next event or tick when a session's queue is full.
            // Reserving first avoids cloning a map that cannot be queued yet.
            if !link.directory_queued
                && self.directory_snapshot.contains_key(key)
                && let Ok(permit) = link.commands.try_reserve()
            {
                permit.send(Packet::Directory(self.directory_snapshot.clone()));
                link.directory_queued = true;
            }
        }
    }

    pub(super) fn observation(&self) -> Member {
        let mut local = self.local.clone();
        local.input_ready = 0;
        local.address = self
            .locations
            .get(&self.own)
            .copied()
            .unwrap_or(local.address);
        local
    }

    pub(super) fn announce(&self) {
        let packet = Arc::new(Packet::Observation(Box::new(self.observation())));
        for link in self.links.values() {
            link.snapshot.send_replace(Some(packet.clone()));
        }
    }

    pub(super) fn remember(&mut self, mut member: Member) -> Result<()> {
        let key = member.node.key.clone();
        ensure!(
            self.trusted().contains(&key)
                || self.joining.as_ref().is_some_and(|(peer, _)| peer == &key)
                || self.additions.iter().any(|member| member.node.key == key),
            "Unknown workspace member"
        );
        member.input_ready = 0;
        member.validate(&self.canonical.hub)?;
        if let Some(address) = self.locations.get(&key) {
            member.address = *address;
        }
        self.observed.insert(key, member);
        self.state_dirty = true;
        self.auto_dirty = true;
        Ok(())
    }

    pub(super) fn connection_error(&mut self, key: String, error: anyhow::Error, outgoing: bool) {
        if let Some(mismatch) = error.downcast_ref::<WorkspaceProtocolMismatch>() {
            if !outgoing && !self.trusted().contains(&mismatch.key) {
                return;
            }
            let reason = mismatch.to_string();
            let previous = self
                .trusted()
                .contains(&mismatch.key)
                .then(|| {
                    self.last_reconnect
                        .insert(mismatch.key.clone(), reason.clone())
                })
                .flatten();
            if key.is_empty() || previous.as_deref() != Some(&reason) {
                self.notify.event(Event::IncompatibleWorkspace {
                    key: mismatch.key.clone(),
                    address: mismatch.address,
                    version: mismatch.version.clone(),
                });
            }
            return;
        }
        if key.is_empty() {
            if outgoing {
                self.user_error(&self.own, error);
            }
            return;
        }
        let event = closure_event(key.clone(), self.trusted().contains(&key), error);
        let changed = match &event {
            Event::Reconnecting { key, reason } => {
                self.last_reconnect
                    .insert(key.clone(), reason.clone())
                    .as_ref()
                    != Some(reason)
            }
            _ => true,
        };
        if changed {
            self.notify.event(event);
        }
    }

    pub(super) fn dial_saved(&self) {
        let enabled = self.connected_once
            || self
                .local
                .node
                .management
                .as_ref()
                .is_none_or(|management| management.application.auto_connect);
        if !enabled {
            return;
        }
        let state = self.handshake();
        for key in self
            .trusted()
            .into_iter()
            .filter(|key| key != &self.own && !self.links.contains_key(key))
        {
            let address = self
                .locations
                .get(&key)
                .copied()
                .or_else(|| state.members.get(&key).map(|member| member.address));
            if let Some(address) = address {
                dial(
                    &self.identity,
                    &self.local,
                    &state,
                    (address, key),
                    Intent::Mesh,
                    self.internal.clone(),
                    None,
                );
            }
        }
    }
}
