//! Append packets, acknowledgements, and per-peer log replication.

use super::{
    Effect, Engine, Entry, MAX_PENDING, Message, Role,
    message::{LogStamp, Received},
};
use anyhow::{Context, Result, ensure};

impl Engine {
    pub(super) fn replicate_all(&mut self, effects: &mut Vec<Effect>) {
        for peer in self.members() {
            if peer != self.own {
                self.replicate(&peer, effects);
            }
        }
    }
    pub(super) fn replicate(&mut self, peer: &str, effects: &mut Vec<Effect>) {
        let initial = self.last_index().saturating_add(1);
        let next = *self.next_index.entry(peer.into()).or_insert(initial);
        if next <= self.hard.snapshot_index {
            let (index, last_term, data) = self.committed();
            self.send(
                peer,
                Message::Snapshot {
                    index,
                    last_term,
                    configuration: self.hard.configuration.clone(),
                    data: data.to_vec(),
                },
                effects,
            );
        } else {
            let prev_index = next - 1;
            let prev_term = self.term_at(prev_index).unwrap_or(0);
            let entries = self.entry(next).cloned().into_iter().collect();
            self.send(
                peer,
                Message::Append {
                    prev_index,
                    prev_term,
                    entries,
                    leader_commit: self.hard.commit_index,
                },
                effects,
            );
        }
    }
    fn conflict_index(&self, index: u64) -> u64 {
        if index > self.last_index() {
            return self.last_index().saturating_add(1);
        }
        if index <= self.hard.snapshot_index {
            return self.hard.snapshot_index.saturating_add(1);
        }
        let term = self.term_at(index).unwrap();
        self.hard
            .entries
            .iter()
            .find(|entry| entry.term == term)
            .map_or(self.hard.snapshot_index + 1, |entry| entry.index)
    }

    pub(super) fn receive_append(
        &mut self,
        received: Received<'_>,
        previous: LogStamp,
        entries: Vec<Entry>,
        leader_commit: u64,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        let LogStamp {
            index: prev_index,
            term: prev_term,
        } = previous;
        ensure!(entries.len() <= 1, "Too many entries in a consensus packet");
        for entry in &entries {
            entry.validate()?;
        }
        if term < self.hard.term {
            self.send(
                from,
                Message::Appended {
                    probe: prev_index,
                    success: false,
                    matched: 0,
                    conflict: self.last_index().saturating_add(1),
                },
                effects,
            );
        } else {
            if term > self.hard.term {
                self.follow(term, None, now_ms);
            }
            self.follow_same_term(Some(from.into()), now_ms);
            if self.term_at(prev_index) != Some(prev_term) {
                let conflict = self.conflict_index(prev_index);
                self.send(
                    from,
                    Message::Appended {
                        probe: prev_index,
                        success: false,
                        matched: 0,
                        conflict,
                    },
                    effects,
                );
            } else {
                let mut next = prev_index
                    .checked_add(1)
                    .context("Consensus index exhausted")?;
                for entry in &entries {
                    ensure!(
                        entry.index == next && entry.term >= prev_term && entry.term <= term,
                        "Invalid appended consensus entry"
                    );
                    if let Some(previous) = self.entry(next) {
                        if previous.term == entry.term {
                            ensure!(
                                previous == entry,
                                "Conflicting consensus entries have the same term"
                            );
                        } else {
                            ensure!(
                                next > self.hard.commit_index,
                                "A leader tried to replace committed workspace data"
                            );
                        }
                    } else {
                        ensure!(
                            next == self.last_index() + 1,
                            "A consensus log contains a gap"
                        );
                    }
                    next = next.checked_add(1).context("Consensus index exhausted")?;
                }
                let matched = next - 1;
                let projected_commit = self.hard.commit_index.max(leader_commit.min(matched));
                let replaced_at = entries
                    .first()
                    .filter(|entry| {
                        self.entry(entry.index)
                            .is_none_or(|previous| previous.term != entry.term)
                    })
                    .map(|entry| entry.index);
                let retained_pending = self
                    .hard
                    .entries
                    .iter()
                    .filter(|entry| {
                        entry.index > projected_commit
                            && !entry.barrier
                            && replaced_at.is_none_or(|index| entry.index < index)
                    })
                    .count();
                let appended_pending = usize::from(entries.first().is_some_and(|entry| {
                    replaced_at.is_some() && entry.index > projected_commit && !entry.barrier
                }));
                ensure!(
                    retained_pending + appended_pending <= MAX_PENDING,
                    "Too many uncommitted workspace entries"
                );
                // All shape, conflict and capacity checks precede the
                // first log mutation. Even an error whose higher term
                // must be persisted leaves a valid durable image.
                next = prev_index + 1;
                for entry in entries {
                    if let Some(previous) = self.entry(next) {
                        if previous.term != entry.term {
                            let offset = self.offset(next).unwrap();
                            self.hard.entries.truncate(offset);
                            self.hard.entries.push(entry);
                        }
                    } else {
                        self.hard.entries.push(entry);
                    }
                    next += 1;
                }
                self.commit_to(leader_commit.min(matched), effects)?;
                self.send(
                    from,
                    Message::Appended {
                        probe: prev_index,
                        success: true,
                        matched,
                        conflict: 0,
                    },
                    effects,
                );
            }
        }
        Ok(())
    }

    pub(super) fn receive_appended(
        &mut self,
        received: Received<'_>,
        probe: u64,
        success: bool,
        matched: u64,
        conflict: u64,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        if term > self.hard.term {
            self.follow(term, None, now_ms);
        }
        if term == self.hard.term && matches!(self.role, Role::Leader) {
            self.last_contact.insert(from.into(), now_ms);
            if success {
                ensure!(
                    matched <= self.last_index() && matched >= probe,
                    "Invalid consensus acknowledgement"
                );
                let previous = self.matched.get(from).copied().unwrap_or(0);
                self.matched.insert(from.into(), previous.max(matched));
                self.next_index
                    .insert(from.into(), previous.max(matched).saturating_add(1));
                self.advance_commit(effects)?;
                if matched < self.last_index() && self.members().contains(from) {
                    self.replicate(from, effects);
                }
            } else if let Some(current) = probe.checked_add(1)
                && self.next_index.get(from).copied() == Some(current)
            {
                let next = conflict.clamp(1, self.last_index().saturating_add(1));
                if next != current {
                    self.next_index.insert(from.into(), next);
                    self.replicate(from, effects);
                }
            }
        }
        Ok(())
    }
}
