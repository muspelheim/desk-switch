//! Durable majority replication for the workspace control plane.
//!
//! The caller must atomically save `hard_state()` after every operation and
//! before delivering any returned effect. Only `Committed` payloads may reach
//! application code or authorize native side effects. Transport identity is
//! supplied separately from each RPC and must come from its pinned Noise link.

mod election;
mod log;
mod membership;
mod message;
mod replication;
mod snapshot;
mod state;
#[cfg(test)]
mod tests;

use super::model::{Key, valid_key};
use anyhow::{Result, ensure};
use std::collections::{BTreeMap, BTreeSet};

pub use message::{Effect, Message, Rpc};
pub use state::{Configuration, Entry, HardState};

pub const HEARTBEAT_MS: u64 = 400;
pub const ELECTION_MIN_MS: u64 = 2_000;
pub const ELECTION_MAX_MS: u64 = 4_000;
// Bound each persisted snapshot and replicated entry before decoding.
const MAX_DATA: usize = 8 * 1024 * 1024;
// Cap queued workspace changes while allowing elections to append barriers.
const MAX_PENDING: usize = 32;

#[derive(Clone, Debug)]
enum Role {
    Follower,
    PreCandidate {
        next_term: u64,
        votes: BTreeSet<Key>,
    },
    Candidate {
        votes: BTreeSet<Key>,
    },
    Leader,
}

#[derive(Debug)]
pub struct Engine {
    own: Key,
    hard: HardState,
    role: Role,
    leader: Option<Key>,
    writable: bool,
    ready_index: u64,
    election_at: u64,
    heartbeat_at: u64,
    quorum_grace: u64,
    now: u64,
    last_contact: BTreeMap<Key, u64>,
    next_index: BTreeMap<Key, u64>,
    matched: BTreeMap<Key, u64>,
}

impl Engine {
    pub fn new(own: Key, hard: HardState, now_ms: u64) -> Result<Self> {
        valid_key(&own)?;
        hard.validate()?;
        let mut engine = Self {
            own,
            hard,
            role: Role::Follower,
            leader: None,
            writable: false,
            ready_index: u64::MAX,
            election_at: now_ms,
            heartbeat_at: now_ms,
            quorum_grace: now_ms,
            now: now_ms,
            last_contact: BTreeMap::new(),
            next_index: BTreeMap::new(),
            matched: BTreeMap::new(),
        };
        engine.reset_election(now_ms);
        if engine.voters().len() == 1 && engine.is_voter(&engine.own) {
            engine.election_at = now_ms;
        }
        Ok(engine)
    }

    pub fn hard_state(&self) -> &HardState {
        &self.hard
    }

    pub fn configuration(&self) -> &Configuration {
        self.hard
            .entries
            .iter()
            .rev()
            .find_map(|entry| entry.configuration.as_ref())
            .unwrap_or(&self.hard.configuration)
    }

    pub fn members(&self) -> BTreeSet<Key> {
        let mut members = self.configuration().members();
        members.extend(self.hard.learners.iter().cloned());
        members
    }

    pub fn voters(&self) -> BTreeSet<Key> {
        self.configuration().members()
    }
    pub fn leader(&self) -> Option<&str> {
        self.leader.as_deref()
    }
    pub fn removed(&self) -> bool {
        self.hard.configuration.voters.contains(&self.own)
            && !self.hard.configuration.state_members().contains(&self.own)
    }

    pub fn writable(&self) -> bool {
        self.writable
    }
    pub fn busy(&self) -> bool {
        self.last_index() > self.hard.commit_index || self.hard.configuration.joint.is_some()
    }

    pub fn tick(&mut self, now_ms: u64) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        let before = self.status();
        let mut effects = Vec::new();
        if matches!(self.role, Role::Leader) {
            if (self.writable || now_ms >= self.quorum_grace) && !self.recent_quorum(now_ms) {
                self.follow(self.hard.term, None, now_ms);
            } else if now_ms >= self.heartbeat_at {
                self.replicate_all(&mut effects);
                self.heartbeat_at = now_ms.saturating_add(HEARTBEAT_MS);
            }
        } else if now_ms >= self.election_at && self.is_voter(&self.own) {
            self.pre_campaign(now_ms, &mut effects)?;
        }
        self.finish(before, &mut effects);
        Ok(effects)
    }

    pub fn propose(&mut self, data: Vec<u8>, now_ms: u64) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        self.can_propose(now_ms)?;
        ensure!(
            !self.busy(),
            "The previous workspace change is still committing"
        );
        let before = self.status();
        let mut effects = Vec::new();
        self.append(data, None, false)?;
        self.advance_commit(&mut effects)?;
        self.replicate_all(&mut effects);
        self.finish(before, &mut effects);
        Ok(effects)
    }

    fn observe(&mut self, now: u64) -> Result<()> {
        ensure!(now >= self.now, "The consensus clock moved backwards");
        self.now = now;
        Ok(())
    }

    fn status(&self) -> (Option<Key>, bool) {
        (self.leader.clone(), self.writable)
    }
    fn finish(&self, before: (Option<Key>, bool), effects: &mut Vec<Effect>) {
        if before != self.status() {
            effects.push(Effect::Leadership {
                leader: self.leader.clone(),
                writable: self.writable,
            });
        }
    }

    fn is_voter(&self, key: &str) -> bool {
        self.configuration().members().contains(key)
    }

    fn send(&self, target: &str, message: Message, effects: &mut Vec<Effect>) {
        effects.push(Effect::Send {
            target: target.into(),
            rpc: Rpc {
                workspace_id: self.hard.workspace_id.clone(),
                term: self.hard.term,
                message,
            },
        });
    }
}
