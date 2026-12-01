//! Consensus messages, effect values, and authenticated message dispatch.

use super::{Configuration, Engine, Entry, state::bytes};
use crate::group::model::Key;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Rpc {
    pub workspace_id: Key,
    pub term: u64,
    pub message: Message,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum Message {
    StageJoint {
        recipient: Key,
        prev_index: u64,
        prev_term: u64,
        prev_configuration: Configuration,
        prev_digest: [u8; 32],
        entry: Box<Entry>,
    },
    PreVote {
        next_term: u64,
        last_index: u64,
        last_term: u64,
    },
    PreVoteReply {
        next_term: u64,
        granted: bool,
    },
    RequestVote {
        last_index: u64,
        last_term: u64,
    },
    Vote {
        granted: bool,
    },
    Append {
        prev_index: u64,
        prev_term: u64,
        entries: Vec<Entry>,
        leader_commit: u64,
    },
    Appended {
        probe: u64,
        success: bool,
        matched: u64,
        conflict: u64,
    },
    Snapshot {
        index: u64,
        last_term: u64,
        configuration: Configuration,
        #[serde(with = "bytes")]
        data: Vec<u8>,
    },
    Snapshotted {
        index: u64,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Effect {
    Send {
        target: Key,
        rpc: Rpc,
    },
    Committed {
        index: u64,
        term: u64,
        data: Vec<u8>,
    },
    Leadership {
        leader: Option<Key>,
        writable: bool,
    },
}

#[derive(Clone, Copy)]
pub(super) struct Received<'a> {
    pub(super) from: &'a str,
    pub(super) term: u64,
    pub(super) now_ms: u64,
}

#[derive(Clone, Copy)]
pub(super) struct LogStamp {
    pub(super) index: u64,
    pub(super) term: u64,
}

impl Engine {
    pub fn receive(&mut self, from: &str, rpc: Rpc, now_ms: u64) -> Result<Vec<Effect>> {
        self.observe(now_ms)?;
        ensure!(
            rpc.workspace_id == self.hard.workspace_id,
            "A different workspace sent a consensus message"
        );
        ensure!(
            from != self.own && self.members().contains(from),
            "Unknown consensus member"
        );
        if !matches!(
            rpc.message,
            Message::Appended { .. } | Message::Snapshotted { .. }
        ) {
            ensure!(
                self.is_voter(from),
                "A workspace learner cannot claim leadership or vote"
            );
        }
        let before = self.status();
        let mut effects = Vec::new();
        let received = Received {
            from,
            term: rpc.term,
            now_ms,
        };
        match rpc.message {
            Message::StageJoint {
                recipient,
                prev_index,
                prev_term,
                prev_configuration,
                prev_digest,
                entry,
            } => self.stage_joint(
                received,
                &recipient,
                LogStamp {
                    index: prev_index,
                    term: prev_term,
                },
                prev_configuration,
                prev_digest,
                *entry,
            )?,
            Message::PreVote {
                next_term,
                last_index,
                last_term,
            } => self.receive_pre_vote(
                received,
                next_term,
                LogStamp {
                    index: last_index,
                    term: last_term,
                },
                &mut effects,
            ),
            Message::PreVoteReply { next_term, granted } => {
                self.receive_pre_vote_reply(received, next_term, granted, &mut effects)?;
            }
            Message::RequestVote {
                last_index,
                last_term,
            } => self.receive_vote_request(
                received,
                LogStamp {
                    index: last_index,
                    term: last_term,
                },
                &mut effects,
            ),
            Message::Vote { granted } => self.receive_vote(received, granted, &mut effects)?,
            Message::Append {
                prev_index,
                prev_term,
                entries,
                leader_commit,
            } => self.receive_append(
                received,
                LogStamp {
                    index: prev_index,
                    term: prev_term,
                },
                entries,
                leader_commit,
                &mut effects,
            )?,
            Message::Appended {
                probe,
                success,
                matched,
                conflict,
            } => {
                self.receive_appended(received, probe, success, matched, conflict, &mut effects)?
            }
            Message::Snapshot {
                index,
                last_term,
                configuration,
                data,
            } => self.receive_snapshot(
                received,
                LogStamp {
                    index,
                    term: last_term,
                },
                configuration,
                data,
                &mut effects,
            )?,
            Message::Snapshotted { index } => {
                self.receive_snapshotted(received, index, &mut effects)?
            }
        }
        self.finish(before, &mut effects);
        Ok(effects)
    }
}
