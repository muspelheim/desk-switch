//! Committed images for replication and for authenticated directory catch-up.

use super::{
    Configuration, Effect, Engine, HardState, MAX_DATA, Message, Role,
    message::{LogStamp, Received},
};
use anyhow::{Result, ensure};
use std::collections::BTreeSet;

impl Engine {
    /// A fresh learner imports only a committed image, never somebody else's
    /// durable vote or an abandoned, uncommitted proposal.
    pub fn export(&self) -> HardState {
        let (index, term, data) = self.committed();
        HardState {
            workspace_id: self.hard.workspace_id.clone(),
            term: self.hard.term,
            voted_for: None,
            configuration: self.hard.configuration.clone(),
            learners: BTreeSet::new(),
            snapshot_index: index,
            snapshot_term: term,
            snapshot: data.to_vec(),
            commit_index: index,
            entries: Vec::new(),
        }
    }

    /// Import a committed directory through an already trusted voter when the
    /// actual leader was admitted while this computer was offline. This keeps
    /// the recipient's own vote and never appoints the directory sender leader.
    pub fn catch_up(
        &mut self,
        from_known: &str,
        image: HardState,
        now_ms: u64,
    ) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        image.validate()?;
        ensure!(
            image.workspace_id == self.hard.workspace_id,
            "A different workspace sent a directory"
        );
        ensure!(
            from_known != self.own && self.hard.configuration.members().contains(from_known),
            "The workspace directory sender is not a committed voter"
        );
        ensure!(
            image.voted_for.is_none()
                && image.learners.is_empty()
                && image.entries.is_empty()
                && image.commit_index == image.snapshot_index,
            "A workspace directory must contain only a committed snapshot"
        );
        ensure!(
            image.commit_index >= self.hard.commit_index,
            "The workspace directory is older than committed settings"
        );
        ensure!(
            self.hard
                .configuration
                .members()
                .is_subset(&image.configuration.members()),
            "The workspace directory would replace trusted voting identities"
        );
        ensure!(
            image.commit_index > 0 || from_known == self.hard.workspace_id,
            "Only the original coordinator may initialize a workspace directory"
        );
        if image.commit_index == self.hard.commit_index {
            let (_, term, data) = self.committed();
            ensure!(
                term == image.snapshot_term
                    && data == image.snapshot.as_slice()
                    && self.hard.configuration == image.configuration,
                "The workspace directory conflicts with committed settings"
            );
            if image.term <= self.hard.term {
                return Ok(Vec::new());
            }
        }
        let before = self.status();
        let mut effects = Vec::new();
        if image.term > self.hard.term {
            self.hard.term = image.term;
            self.hard.voted_for = None;
        }
        if image.commit_index > self.hard.commit_index {
            let retain = self.term_at(image.commit_index) == Some(image.snapshot_term)
                && self.data_at(image.commit_index) == image.snapshot.as_slice()
                && self.configuration_at(image.commit_index) == &image.configuration;
            let tail = if retain {
                self.hard
                    .entries
                    .iter()
                    .filter(|entry| entry.index > image.commit_index)
                    .cloned()
                    .collect()
            } else {
                Vec::new()
            };
            self.hard.snapshot_index = image.snapshot_index;
            self.hard.snapshot_term = image.snapshot_term;
            self.hard.snapshot = image.snapshot.clone();
            self.hard.commit_index = image.commit_index;
            self.hard.configuration = image.configuration;
            self.hard.entries = tail;
            for key in self.hard.configuration.members() {
                self.hard.learners.remove(&key);
            }
            effects.push(Effect::Committed {
                index: image.commit_index,
                term: image.snapshot_term,
                data: image.snapshot,
            });
        }
        self.follow_same_term(None, now_ms);
        self.finish(before, &mut effects);
        Ok(effects)
    }

    pub(super) fn receive_snapshot(
        &mut self,
        received: Received<'_>,
        stamp: LogStamp,
        configuration: Configuration,
        data: Vec<u8>,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        let LogStamp {
            index,
            term: last_term,
        } = stamp;
        configuration.validate()?;
        ensure!(
            data.len() <= MAX_DATA
                && index > 0
                && index < u64::MAX
                && last_term > 0
                && last_term <= term,
            "Invalid consensus snapshot"
        );
        if term >= self.hard.term {
            if term > self.hard.term {
                self.follow(term, None, now_ms);
            }
            self.follow_same_term(Some(from.into()), now_ms);
            if index == self.hard.commit_index {
                let (_, committed_term, committed_data) = self.committed();
                ensure!(
                    committed_term == last_term
                        && committed_data == data.as_slice()
                        && self.hard.configuration == configuration,
                    "A snapshot conflicts with committed workspace data"
                );
            }
            if index > self.hard.commit_index {
                let retain = self.term_at(index) == Some(last_term)
                    && self.data_at(index) == data.as_slice()
                    && self.configuration_at(index) == &configuration;
                let tail = if retain {
                    self.hard
                        .entries
                        .iter()
                        .filter(|entry| entry.index > index)
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                self.hard.snapshot_index = index;
                self.hard.snapshot_term = last_term;
                self.hard.snapshot = data.clone();
                self.hard.configuration = configuration;
                self.hard.commit_index = index;
                self.hard.entries = tail;
                effects.push(Effect::Committed {
                    index,
                    term: last_term,
                    data,
                });
            }
            self.send(from, Message::Snapshotted { index }, effects);
        } else {
            self.send(
                from,
                Message::Appended {
                    probe: index,
                    success: false,
                    matched: 0,
                    conflict: self.last_index().saturating_add(1),
                },
                effects,
            );
        }
        Ok(())
    }

    pub(super) fn receive_snapshotted(
        &mut self,
        received: Received<'_>,
        index: u64,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        if term > self.hard.term {
            self.follow(term, None, now_ms);
        }
        if term == self.hard.term && matches!(self.role, Role::Leader) {
            ensure!(
                index <= self.hard.commit_index,
                "Invalid snapshot acknowledgement"
            );
            self.last_contact.insert(from.into(), now_ms);
            let matched = self.matched.get(from).copied().unwrap_or(0).max(index);
            self.matched.insert(from.into(), matched);
            self.next_index
                .insert(from.into(), matched.saturating_add(1));
            self.replicate(from, effects);
        }
        Ok(())
    }
}
