//! Consensus log access, commit advancement, and bounded compaction.

use super::{Configuration, Effect, Engine, Entry, MAX_DATA, MAX_PENDING};
use anyhow::{Context, Result, ensure};

// Compact the committed prefix when either its entry or byte count reaches this limit.
pub(super) const COMPACT_ENTRIES: u64 = 32;
const COMPACT_BYTES: usize = 8 * 1024 * 1024;

impl Engine {
    pub fn committed(&self) -> (u64, u64, &[u8]) {
        let index = self.hard.commit_index;
        (
            index,
            self.term_at(index).expect("validated committed entry"),
            self.data_at(index),
        )
    }

    pub(super) fn last_index(&self) -> u64 {
        self.hard
            .entries
            .last()
            .map_or(self.hard.snapshot_index, |entry| entry.index)
    }
    pub(super) fn last_term(&self) -> u64 {
        self.hard
            .entries
            .last()
            .map_or(self.hard.snapshot_term, |entry| entry.term)
    }
    pub(super) fn offset(&self, index: u64) -> Option<usize> {
        index
            .checked_sub(self.hard.snapshot_index + 1)
            .and_then(|offset| usize::try_from(offset).ok())
    }
    pub(super) fn entry(&self, index: u64) -> Option<&Entry> {
        self.offset(index)
            .and_then(|offset| self.hard.entries.get(offset))
    }
    pub(super) fn data_at(&self, index: u64) -> &[u8] {
        if index == self.hard.snapshot_index {
            return &self.hard.snapshot;
        }
        self.hard
            .entries
            .iter()
            .rev()
            .find(|entry| entry.index <= index && !entry.barrier)
            .map_or(&self.hard.snapshot, |entry| &entry.data)
    }
    pub(super) fn configuration_at(&self, index: u64) -> &Configuration {
        self.hard
            .entries
            .iter()
            .rev()
            .filter(|entry| entry.index <= index)
            .find_map(|entry| entry.configuration.as_ref())
            .unwrap_or(&self.hard.configuration)
    }
    pub(super) fn term_at(&self, index: u64) -> Option<u64> {
        if index == self.hard.snapshot_index {
            Some(self.hard.snapshot_term)
        } else {
            self.entry(index).map(|entry| entry.term)
        }
    }

    pub(super) fn append(
        &mut self,
        data: Vec<u8>,
        configuration: Option<Configuration>,
        barrier: bool,
    ) -> Result<u64> {
        ensure!(data.len() <= MAX_DATA, "Consensus payload is too large");
        ensure!(
            barrier
                || self
                    .hard
                    .entries
                    .iter()
                    .filter(|entry| entry.index > self.hard.commit_index && !entry.barrier)
                    .count()
                    < MAX_PENDING,
            "Too many pending workspace changes"
        );
        let index = self
            .last_index()
            .checked_add(1)
            .context("Consensus index exhausted")?;
        let entry = Entry {
            index,
            term: self.hard.term,
            barrier,
            data,
            configuration,
        };
        entry.validate()?;
        self.hard.entries.push(entry);
        self.matched.insert(self.own.clone(), index);
        Ok(index)
    }

    pub(super) fn advance_commit(&mut self, effects: &mut Vec<Effect>) -> Result<()> {
        let configuration = self.configuration().clone();
        let mut committed = self.hard.commit_index;
        for entry in self.hard.entries.iter().rev() {
            if entry.index <= committed {
                break;
            }
            if entry.term != self.hard.term {
                continue;
            }
            let matched = self
                .matched
                .iter()
                .filter(|(_, index)| **index >= entry.index)
                .map(|(key, _)| key.clone())
                .collect();
            if configuration.quorum(&matched) {
                committed = entry.index;
                break;
            }
        }
        self.commit_to(committed, effects)?;
        if self.hard.commit_index >= self.ready_index {
            self.writable = true;
        }
        if self.last_index() == self.hard.commit_index
            && let Some(next) = self.hard.configuration.joint.clone()
        {
            // Deliver the committed joint change to retiring voters before
            // the final configuration stops routing replication to them.
            for peer in self
                .hard
                .configuration
                .voters
                .difference(&next)
                .cloned()
                .collect::<Vec<_>>()
            {
                self.replicate(&peer, effects);
            }
            let single = next.len() == 1 && next.contains(&self.own);
            let data = self.committed().2.to_vec();
            let index = self.append(
                data,
                Some(Configuration {
                    voters: next,
                    joint: None,
                }),
                false,
            )?;
            if single {
                self.commit_to(index, effects)?;
            }
            self.replicate_all(effects);
        }
        Ok(())
    }
    pub(super) fn commit_to(&mut self, index: u64, effects: &mut Vec<Effect>) -> Result<()> {
        if index <= self.hard.commit_index {
            return Ok(());
        }
        ensure!(
            index <= self.last_index(),
            "Invalid consensus commit frontier"
        );
        let mut data = self.committed().2.to_vec();
        for next in self.hard.commit_index + 1..=index {
            let entry = self
                .entry(next)
                .context("A committed entry is missing")?
                .clone();
            if let Some(configuration) = &entry.configuration {
                self.hard.configuration = configuration.clone();
                for key in configuration.members() {
                    self.hard.learners.remove(&key);
                }
            }
            if !entry.barrier {
                data = entry.data;
            }
            // Intermediate no-ops need no application work. The final one
            // advances the authority stamp with the resolved preceding state.
            if !entry.barrier || next == index {
                effects.push(Effect::Committed {
                    index: entry.index,
                    term: entry.term,
                    data: data.clone(),
                });
            }
        }
        self.hard.commit_index = index;
        let bytes = self
            .hard
            .entries
            .iter()
            .filter(|entry| entry.index <= index)
            .map(|entry| entry.data.len())
            .sum::<usize>();
        if index - self.hard.snapshot_index >= COMPACT_ENTRIES || bytes >= COMPACT_BYTES {
            let entry = self.entry(index).unwrap().clone();
            self.hard.snapshot_index = index;
            self.hard.snapshot_term = entry.term;
            self.hard.snapshot = data;
            self.hard.entries.retain(|entry| entry.index > index);
        }
        Ok(())
    }
}
