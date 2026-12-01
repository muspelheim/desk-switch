//! Durable voting configuration, log entries, and persisted state validation.

use super::{MAX_DATA, MAX_PENDING};
use crate::group::model::{Key, valid_key};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const MAX_MEMBERS: usize = 256;

pub(super) mod bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(data: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(data))
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        if encoded.len() > super::super::MAX_DATA.div_ceil(3) * 4 {
            return Err(serde::de::Error::custom("Consensus payload is too large"));
        }
        let data = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .map_err(serde::de::Error::custom)?;
        if data.len() > super::super::MAX_DATA {
            return Err(serde::de::Error::custom("Consensus payload is too large"));
        }
        Ok(data)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Configuration {
    pub voters: BTreeSet<Key>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joint: Option<BTreeSet<Key>>,
}

impl Configuration {
    pub(super) fn validate(&self) -> Result<()> {
        for voters in std::iter::once(&self.voters).chain(self.joint.iter()) {
            ensure!(
                !voters.is_empty() && voters.len() <= MAX_MEMBERS,
                "Invalid workspace voting membership"
            );
            for key in voters {
                valid_key(key)?;
            }
        }
        if let Some(joint) = &self.joint {
            ensure!(
                (self.voters.is_subset(joint) && joint.len() == self.voters.len() + 1)
                    || (joint.is_subset(&self.voters) && joint.len() + 1 == self.voters.len()),
                "Invalid joint workspace membership"
            );
        }
        Ok(())
    }

    pub fn members(&self) -> BTreeSet<Key> {
        let mut members = self.voters.clone();
        if let Some(joint) = &self.joint {
            members.extend(joint.iter().cloned());
        }
        members
    }

    pub fn state_members(&self) -> &BTreeSet<Key> {
        self.joint.as_ref().unwrap_or(&self.voters)
    }

    pub(super) fn quorum(&self, votes: &BTreeSet<Key>) -> bool {
        let majority =
            |members: &BTreeSet<Key>| members.intersection(votes).count() > members.len() / 2;
        majority(&self.voters) && self.joint.as_ref().is_none_or(majority)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Entry {
    pub index: u64,
    pub term: u64,
    #[serde(default)]
    pub barrier: bool,
    #[serde(with = "bytes")]
    pub data: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configuration: Option<Configuration>,
}

impl Entry {
    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.index > 0 && self.index < u64::MAX && self.term > 0,
            "Invalid consensus entry"
        );
        ensure!(
            self.data.len() <= MAX_DATA,
            "Consensus payload is too large"
        );
        ensure!(
            !self.barrier || (self.data.is_empty() && self.configuration.is_none()),
            "An election barrier cannot contain workspace changes"
        );
        if let Some(configuration) = &self.configuration {
            configuration.validate()?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct HardState {
    pub workspace_id: Key,
    pub term: u64,
    pub voted_for: Option<Key>,
    pub configuration: Configuration,
    #[serde(default)]
    pub learners: BTreeSet<Key>,
    pub snapshot_index: u64,
    pub snapshot_term: u64,
    #[serde(with = "bytes")]
    pub snapshot: Vec<u8>,
    pub commit_index: u64,
    pub entries: Vec<Entry>,
}

impl HardState {
    pub fn bootstrap(workspace_id: Key, voters: BTreeSet<Key>, data: Vec<u8>) -> Result<Self> {
        let state = Self {
            workspace_id,
            term: 0,
            voted_for: None,
            configuration: Configuration {
                voters,
                joint: None,
            },
            learners: BTreeSet::new(),
            snapshot_index: 0,
            snapshot_term: 0,
            snapshot: data,
            commit_index: 0,
            entries: Vec::new(),
        };
        state.validate()?;
        Ok(state)
    }

    pub fn validate(&self) -> Result<()> {
        valid_key(&self.workspace_id)?;
        self.configuration.validate()?;
        ensure!(
            self.learners.len() <= MAX_MEMBERS,
            "Too many workspace learners"
        );
        for key in &self.learners {
            valid_key(key)?;
        }
        if let Some(vote) = &self.voted_for {
            valid_key(vote)?;
        }
        ensure!(
            self.snapshot.len() <= MAX_DATA,
            "Consensus snapshot is too large"
        );
        ensure!(
            self.snapshot_term <= self.term
                && (self.snapshot_index == 0) == (self.snapshot_term == 0),
            "Invalid consensus snapshot stamp"
        );
        let mut index = self.snapshot_index;
        let mut term = self.snapshot_term;
        for entry in &self.entries {
            entry.validate()?;
            index = index.checked_add(1).context("Consensus index exhausted")?;
            ensure!(
                entry.index == index && entry.term >= term && entry.term <= self.term,
                "Invalid persisted consensus log"
            );
            term = entry.term;
        }
        ensure!(
            self.snapshot_index <= self.commit_index
                && self.commit_index <= index
                && index < u64::MAX,
            "Invalid consensus commit index"
        );
        ensure!(
            self.entries
                .iter()
                .filter(|entry| entry.index > self.commit_index && !entry.barrier)
                .count()
                <= MAX_PENDING,
            "Too many uncommitted workspace entries"
        );
        Ok(())
    }
}
