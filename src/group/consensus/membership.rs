//! Joint-voter changes and delivery of a pending admission to its learner.

use super::{
    Configuration, Effect, Engine, Entry, Message, Rpc,
    message::{LogStamp, Received},
};
use crate::group::model::{Key, valid_key};
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

impl Engine {
    /// Seed an already-consented learner after a restart interrupted its first
    /// joint-entry delivery. The caller sends a committed directory first.
    /// This packet grants no leadership or application-side authority.
    pub fn export_pending_joint(&self) -> Option<Rpc> {
        if self.hard.commit_index == 0
            || self.hard.configuration.joint.is_some()
            || !self.hard.configuration.voters.contains(&self.own)
        {
            return None;
        }
        let entry = self.entry(self.hard.commit_index.checked_add(1)?)?;
        let configuration = entry.configuration.as_ref()?;
        if entry.barrier || configuration.voters != self.hard.configuration.voters {
            return None;
        }
        let joint = configuration.joint.as_ref()?;
        let mut added = joint.difference(&configuration.voters);
        let recipient = added.next()?.clone();
        if added.next().is_some() {
            return None;
        }
        let (prev_index, prev_term, data) = self.committed();
        Some(Rpc {
            workspace_id: self.hard.workspace_id.clone(),
            term: self.hard.term,
            message: Message::StageJoint {
                recipient,
                prev_index,
                prev_term,
                prev_configuration: self.hard.configuration.clone(),
                prev_digest: Sha256::digest(data).into(),
                entry: Box::new(entry.clone()),
            },
        })
    }

    pub fn begin_add(&mut self, peer: Key, data: Vec<u8>, now_ms: u64) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        self.can_propose(now_ms)?;
        ensure!(
            !self.busy(),
            "A workspace membership change is still committing"
        );
        valid_key(&peer)?;
        let old = self.hard.configuration.voters.clone();
        ensure!(
            !old.contains(&peer),
            "This computer is already a workspace voter"
        );
        let mut next = old.clone();
        next.insert(peer);
        self.change_membership(old, next, data)
    }

    pub fn begin_remove(&mut self, peer: &str, data: Vec<u8>, now_ms: u64) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        self.can_propose(now_ms)?;
        ensure!(
            !self.busy(),
            "A workspace membership change is still committing"
        );
        ensure!(peer != self.own, "The coordinator cannot remove itself");
        let old = self.hard.configuration.voters.clone();
        let mut next = old.clone();
        ensure!(next.remove(peer), "This computer is not a workspace voter");
        let remaining = Configuration {
            voters: next.clone(),
            joint: None,
        };
        ensure!(
            remaining.quorum(&self.recent_voters(now_ms)),
            "Connect a majority of the remaining computers before removing this computer"
        );
        self.change_membership(old, next, data)
    }

    fn change_membership(
        &mut self,
        old: BTreeSet<Key>,
        next: BTreeSet<Key>,
        data: Vec<u8>,
    ) -> Result<Vec<Effect>> {
        let configuration = Configuration {
            voters: old,
            joint: Some(next),
        };
        configuration.validate()?;
        let before = self.status();
        let mut effects = Vec::new();
        self.append(data, Some(configuration), false)?;
        self.advance_commit(&mut effects)?;
        self.replicate_all(&mut effects);
        self.finish(before, &mut effects);
        Ok(effects)
    }

    pub(super) fn stage_joint(
        &mut self,
        received: Received<'_>,
        recipient: &str,
        previous: LogStamp,
        prev_configuration: Configuration,
        prev_digest: [u8; 32],
        entry: Entry,
    ) -> Result<()> {
        let Received { from, term, .. } = received;
        let LogStamp {
            index: prev_index,
            term: prev_term,
        } = previous;
        entry.validate()?;
        prev_configuration.validate()?;
        ensure!(
            recipient == self.own
                && self.hard.configuration.members().contains(from)
                && prev_configuration.voters.contains(from),
            "A pending membership seed must target its trusted learner"
        );
        let configuration = entry
            .configuration
            .as_ref()
            .context("A membership seed is missing its joint voter roster")?;
        let joint = configuration
            .joint
            .as_ref()
            .context("A membership seed is not a joint voter roster")?;
        ensure!(
            !entry.barrier
                && prev_index > 0
                && prev_term > 0
                && prev_configuration.joint.is_none()
                && entry.index
                    == prev_index
                        .checked_add(1)
                        .context("Consensus index exhausted")?
                && entry.term >= prev_term
                && entry.term <= term
                && configuration.voters == prev_configuration.voters
                && joint
                    .difference(&configuration.voters)
                    .eq(std::iter::once(&self.own)),
            "The pending membership seed does not add exactly its intended learner"
        );
        if self.hard.configuration.members().contains(&self.own)
            || self.hard.commit_index > prev_index
        {
            // A delayed admission seed cannot change an existing
            // voter or roll a newer committed directory backwards.
            return Ok(());
        }
        ensure!(
            prev_configuration == self.hard.configuration,
            "The pending membership seed has a different committed voter roster"
        );
        let (committed_index, committed_term, committed_data) = self.committed();
        let committed_digest: [u8; 32] = Sha256::digest(committed_data).into();
        ensure!(
            prev_index == committed_index
                && prev_term == committed_term
                && prev_digest == committed_digest
                && entry.term <= self.hard.term,
            "The pending membership seed has a different committed prefix"
        );
        if let Some(existing) = self.entry(entry.index) {
            ensure!(
                existing == &entry,
                "A membership seed conflicts with an existing durable entry"
            );
        } else {
            ensure!(
                self.last_index() == prev_index,
                "A membership seed would replace a durable log suffix"
            );
            // Keep the recipient's own term/vote and every existing
            // entry. Normal joint election and replication must still
            // commit this record before it reaches application code.
            self.hard.entries.push(entry);
        }
        Ok(())
    }
}
