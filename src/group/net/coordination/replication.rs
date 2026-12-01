//! Applies committed effects and prepares proposals from member observations.

use super::{Control, Coordination, durability::local_failure};
use crate::group::{
    consensus::{Effect, Engine},
    model::{Authority, Workspace},
    net::{Action, Event, actions::apply_global, links::send, protocol::Packet, storage::save},
};
use anyhow::{Context, Result, ensure};

impl Control {
    pub(super) fn effects(&mut self, result: Result<Vec<Effect>>) -> Result<()> {
        // Also persist a higher term observed by an operation that rejected a
        // malformed packet. No outgoing effect may precede this write.
        self.persist()?;
        for effect in result? {
            match effect {
                Effect::Send { target, rpc } => {
                    // A missing/busy link is retried by the next heartbeat;
                    // dropping an RPC never acknowledges or commits a write.
                    let _ = send(&self.links, &target, Packet::Consensus(rpc));
                }
                Effect::Committed { index, term, data } => {
                    (|| -> Result<()> {
                        let mut state: Workspace = serde_json::from_slice(&data)?;
                        ensure!(
                            state.workspace_id() == self.workspace_id(),
                            "Workspace identity changed in committed data"
                        );
                        if let Some(leader) = self.engine.as_ref().and_then(Engine::leader) {
                            ensure!(
                                state.members.contains_key(leader),
                                "Committed coordinator is not a member"
                            );
                            state.hub = leader.to_owned();
                        }
                        state.authority = Some(Authority {
                            workspace_id: self.workspace_id().to_owned(),
                            term,
                            index,
                        });
                        state.validate()?;
                        self.canonical = state;
                        self.state_dirty = true;
                        self.auto_dirty = true;
                        self.additions.retain(|member| {
                            !self.canonical.members.contains_key(&member.node.key)
                        });
                        if self.canonical.members.contains_key(&self.own) {
                            self.joining = None;
                            save(&self.dir, &self.canonical)?;
                        }
                        Ok(())
                    })()
                    .map_err(local_failure)?;
                }
                Effect::Leadership { .. } => {}
            }
        }
        Ok(())
    }

    fn proposal_effects(
        &mut self,
        result: Result<Vec<Effect>>,
        source: Option<&str>,
    ) -> Result<bool> {
        // Losing a lease or rejecting a user's oversized proposal is a normal
        // operation failure. A durable-store failure still stops the voter.
        self.persist()?;
        match result {
            Ok(effects) => {
                self.effects(Ok(effects))?;
                Ok(true)
            }
            Err(error) => {
                if let Some(source) = source {
                    self.user_error(source, error);
                }
                Ok(false)
            }
        }
    }

    pub(super) fn refresh(&mut self) -> Result<()> {
        if let Some(engine) = &self.engine
            && engine.committed().1 > 0
            && engine.committed().1 == engine.hard_state().term
            && let Some(leader) = engine.leader()
            && self.canonical.members.contains_key(leader)
            && (self.canonical.hub != leader
                || self
                    .canonical
                    .authority
                    .as_ref()
                    .is_none_or(|authority| authority.index != engine.committed().0))
        {
            self.canonical.hub = leader.to_owned();
            self.canonical.authority = Some(Authority {
                workspace_id: engine.hard_state().workspace_id.clone(),
                term: engine.committed().1,
                index: engine.committed().0,
            });
            self.state_dirty = true;
        }
        if !self.state_dirty {
            return Ok(());
        }
        self.state_dirty = false;
        if !self.canonical.members.contains_key(&self.own) {
            return Ok(());
        }
        let trusted = self.trusted();
        self.links.active.retain(|key, _| {
            trusted.contains(key)
                || self.joining.as_ref().is_some_and(|(peer, _)| peer == key)
                || self.additions.iter().any(|member| member.node.key == *key)
        });
        self.links
            .retired
            .retain(|key, _| self.links.active.contains_key(key));
        let mut state = self.canonical.clone();
        let confirmation = state.confirmed_monitor.clone();
        for (key, observation) in &self.observed {
            if state.members.contains_key(key) {
                let mut node = observation.node.clone();
                node.monitor_error = state.members[key].node.monitor_error.clone();
                state.update_node(key, node, observation.native_output, 0)?;
            }
        }
        // Raw device observations cannot themselves authorize a global change.
        // The leader commits a binding invalidation in drive() below.
        state.confirmed_monitor = confirmation;
        for (key, member) in &mut state.members {
            member.online = key == &self.own || self.links.contains_key(key);
            if let Some(address) = self.locations.get(key) {
                member.address = *address;
            }
        }
        state.validate()?;
        if state != self.visible {
            self.visible = state;
            self.notify.state(&self.visible);
        }
        Ok(())
    }

    pub(super) fn coordination(&mut self) {
        let trusted = self.trusted();
        let leader = self
            .engine
            .as_ref()
            .and_then(Engine::leader)
            .map(str::to_owned);
        let writable = self.engine.as_ref().is_some_and(|engine| {
            if !self.canonical.members.contains_key(&self.own) {
                return false;
            }
            if engine.leader() == Some(self.own.as_str()) {
                return engine.writable();
            }
            engine
                .leader()
                .is_some_and(|key| self.links.contains_key(key))
                && engine.hard_state().term > 0
                && engine.committed().1 == engine.hard_state().term
        });
        let online = usize::from(trusted.contains(&self.own))
            + self
                .links
                .keys()
                .filter(|key| trusted.contains(*key))
                .count();
        let status = Coordination {
            leader,
            writable,
            online,
            quorum: self
                .engine
                .as_ref()
                .map(|engine| engine.voters().len() / 2 + 1)
                .unwrap_or(trusted.len() / 2 + 1),
        };
        if self.last_coordination.as_ref() != Some(&status) {
            self.notify.event(Event::Coordination {
                leader: status.leader.clone(),
                writable: status.writable,
                online: status.online,
                quorum: status.quorum,
            });
            self.last_coordination = Some(status);
        }
    }

    pub(super) fn leader_ready(&self) -> bool {
        self.engine
            .as_ref()
            .is_some_and(|engine| engine.leader() == Some(self.own.as_str()) && engine.writable())
    }

    pub(super) fn drive(&mut self) -> Result<()> {
        self.refresh()?;
        if !self.leader_ready() {
            while let Some((source, _)) = self.actions.pop_front() {
                self.user_error(
                    &source,
                    anyhow::anyhow!(
                        "The workspace coordinator changed; review and retry the change"
                    ),
                );
            }
            self.coordination();
            return Ok(());
        }
        if self.engine.as_ref().is_some_and(Engine::busy) {
            self.coordination();
            return Ok(());
        }
        let now = self.now();
        if let Some(member) = self.additions.pop_front() {
            let mut candidate = self.visible.clone();
            candidate
                .members
                .insert(member.node.key.clone(), member.clone());
            candidate.revision = candidate
                .revision
                .checked_add(1)
                .filter(|value| *value < u64::MAX)
                .context("Workspace revision exhausted")?;
            candidate.validate()?;
            let result = self.engine.as_mut().unwrap().begin_add(
                member.node.key,
                serde_json::to_vec(&candidate)?,
                now,
            );
            let source = self.own.clone();
            self.proposal_effects(result, Some(&source))?;
        } else if let Some((source, action)) = self.actions.pop_front() {
            let mut candidate = self.visible.clone();
            let retiring = match &action {
                Action::RemoveMember { key } => Some(key.clone()),
                _ => None,
            };
            match apply_global(action, &source, &mut candidate) {
                Ok(()) => {
                    if candidate != self.visible {
                        candidate.validate()?;
                        let engine = self.engine.as_mut().unwrap();
                        let data = serde_json::to_vec(&candidate)?;
                        let result = if let Some(key) = retiring {
                            engine.begin_remove(&key, data, now)
                        } else {
                            engine.propose(data, now)
                        };
                        self.proposal_effects(result, Some(&source))?;
                    }
                }
                Err(error) => self.user_error(&source, error),
            }
        } else if self.auto_dirty || self.canonical.switch_pending() {
            self.auto_dirty = false;
            let mut candidate = self.visible.clone();
            let before = (
                candidate.settings.clone(),
                candidate.active_input.clone(),
                candidate.input_intent.clone(),
                candidate.activation,
                candidate.monitor_command.clone(),
                candidate.confirmed_monitor.clone(),
            );
            let binding_changed = self.canonical.members.iter().any(|(key, previous)| {
                self.visible.members.get(key).is_some_and(|current| {
                    previous.node.monitor.id != current.node.monitor.id
                        || previous.node.monitor.input != current.node.monitor.input
                        || previous.node.monitor.enabled != current.node.monitor.enabled
                })
            });
            if binding_changed {
                candidate.confirmed_monitor = None;
            }
            candidate.bind_microphone();
            candidate.expire_monitor();
            candidate.reconcile_input();
            let after = (
                candidate.settings.clone(),
                candidate.active_input.clone(),
                candidate.input_intent.clone(),
                candidate.activation,
                candidate.monitor_command.clone(),
                candidate.confirmed_monitor.clone(),
            );
            if before != after {
                if candidate.revision == self.visible.revision {
                    candidate.revision = candidate
                        .revision
                        .checked_add(1)
                        .filter(|value| *value < u64::MAX)
                        .context("Workspace revision exhausted")?;
                }
                candidate.validate()?;
                let result = self
                    .engine
                    .as_mut()
                    .unwrap()
                    .propose(serde_json::to_vec(&candidate)?, now);
                self.auto_dirty = !self.proposal_effects(result, None)?;
            }
        }
        self.refresh()?;
        self.coordination();
        Ok(())
    }
}
