//! Election timers, voting, and leadership transitions.

use super::{
    ELECTION_MAX_MS, ELECTION_MIN_MS, Effect, Engine, HEARTBEAT_MS, Message, Role,
    message::{LogStamp, Received},
};
use crate::group::model::Key;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

impl Engine {
    fn up_to_date(&self, index: u64, term: u64) -> bool {
        (term, index) >= (self.last_term(), self.last_index())
    }
    pub(super) fn reset_election(&mut self, now: u64) {
        let mut hash = Sha256::new();
        hash.update(self.own.as_bytes());
        hash.update(self.hard.term.to_le_bytes());
        hash.update(now.to_le_bytes());
        let digest = hash.finalize();
        let jitter = u64::from_le_bytes(digest[..8].try_into().unwrap());
        self.election_at =
            now.saturating_add(ELECTION_MIN_MS + jitter % (ELECTION_MAX_MS - ELECTION_MIN_MS + 1));
    }
    pub(super) fn follow(&mut self, term: u64, leader: Option<Key>, now: u64) {
        if term > self.hard.term {
            self.hard.term = term;
            self.hard.voted_for = None;
        }
        self.follow_same_term(leader, now);
    }
    pub(super) fn follow_same_term(&mut self, leader: Option<Key>, now: u64) {
        self.role = Role::Follower;
        self.leader = leader;
        self.writable = false;
        self.next_index.clear();
        self.matched.clear();
        self.reset_election(now);
    }

    pub(super) fn pre_campaign(&mut self, now: u64, effects: &mut Vec<Effect>) -> Result<()> {
        let next_term = self
            .hard
            .term
            .checked_add(1)
            .context("Consensus term exhausted")?;
        let votes = BTreeSet::from([self.own.clone()]);
        self.role = Role::PreCandidate {
            next_term,
            votes: votes.clone(),
        };
        self.leader = None;
        self.writable = false;
        self.reset_election(now);
        if self.configuration().quorum(&votes) {
            return self.campaign(now, effects);
        }
        for peer in self.voters().into_iter().filter(|peer| peer != &self.own) {
            self.send(
                &peer,
                Message::PreVote {
                    next_term,
                    last_index: self.last_index(),
                    last_term: self.last_term(),
                },
                effects,
            );
        }
        Ok(())
    }
    fn campaign(&mut self, now: u64, effects: &mut Vec<Effect>) -> Result<()> {
        self.hard.term = self
            .hard
            .term
            .checked_add(1)
            .context("Consensus term exhausted")?;
        self.hard.voted_for = Some(self.own.clone());
        let votes = BTreeSet::from([self.own.clone()]);
        self.role = Role::Candidate {
            votes: votes.clone(),
        };
        self.leader = None;
        self.writable = false;
        self.reset_election(now);
        if self.configuration().quorum(&votes) {
            return self.become_leader(now, effects);
        }
        for peer in self.voters().into_iter().filter(|peer| peer != &self.own) {
            self.send(
                &peer,
                Message::RequestVote {
                    last_index: self.last_index(),
                    last_term: self.last_term(),
                },
                effects,
            );
        }
        Ok(())
    }
    fn become_leader(&mut self, now: u64, effects: &mut Vec<Effect>) -> Result<()> {
        // Reserve a current-term no-op before claiming leadership. Failure
        // leaves a non-writable candidate, never a leader unable to progress.
        let ready_index = self.append(Vec::new(), None, true)?;
        self.role = Role::Leader;
        self.leader = Some(self.own.clone());
        self.writable = false;
        self.quorum_grace = now.saturating_add(ELECTION_MAX_MS);
        self.heartbeat_at = now.saturating_add(HEARTBEAT_MS);
        self.last_contact.clear();
        self.next_index = self
            .members()
            .into_iter()
            .map(|key| (key, ready_index))
            .collect();
        self.matched.clear();
        self.matched.insert(self.own.clone(), ready_index);
        self.ready_index = ready_index;
        self.advance_commit(effects)?;
        self.replicate_all(effects);
        Ok(())
    }

    pub(super) fn recent_voters(&self, now: u64) -> BTreeSet<Key> {
        let mut votes = BTreeSet::from([self.own.clone()]);
        for (key, seen) in &self.last_contact {
            if now.saturating_sub(*seen) < ELECTION_MIN_MS {
                votes.insert(key.clone());
            }
        }
        votes
    }
    pub(super) fn recent_quorum(&self, now: u64) -> bool {
        // An admitted learner cannot vote until it receives the pending joint
        // entry. Keep the existing leader alive using committed voters while
        // it replicates that entry. Elections and commits still require the
        // latest joint configuration, and busy() blocks unrelated proposals.
        self.hard.configuration.quorum(&self.recent_voters(now))
    }
    pub(super) fn can_propose(&self, now: u64) -> Result<()> {
        ensure!(
            matches!(self.role, Role::Leader) && self.writable,
            "Waiting for a workspace majority"
        );
        ensure!(
            self.recent_quorum(now),
            "The workspace majority is unavailable"
        );
        Ok(())
    }

    pub(super) fn receive_pre_vote(
        &self,
        received: Received<'_>,
        next_term: u64,
        last: LogStamp,
        effects: &mut Vec<Effect>,
    ) {
        let Received { from, now_ms, .. } = received;
        let LogStamp {
            index: last_index,
            term: last_term,
        } = last;
        let leader_recent = self.leader.is_some() && now_ms < self.election_at;
        let granted = self.is_voter(&self.own)
            && next_term > self.hard.term
            && !leader_recent
            && !matches!(self.role, Role::Leader)
            && self.up_to_date(last_index, last_term);
        self.send(from, Message::PreVoteReply { next_term, granted }, effects);
    }

    pub(super) fn receive_pre_vote_reply(
        &mut self,
        received: Received<'_>,
        next_term: u64,
        granted: bool,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        if term > self.hard.term {
            self.follow(term, None, now_ms);
        } else if granted {
            let votes = match &mut self.role {
                Role::PreCandidate {
                    next_term: expected,
                    votes,
                } if *expected == next_term => {
                    votes.insert(from.into());
                    Some(votes.clone())
                }
                _ => None,
            };
            if votes
                .as_ref()
                .is_some_and(|votes| self.configuration().quorum(votes))
            {
                self.campaign(now_ms, effects)?;
            }
        }
        Ok(())
    }

    pub(super) fn receive_vote_request(
        &mut self,
        received: Received<'_>,
        last: LogStamp,
        effects: &mut Vec<Effect>,
    ) {
        let Received { from, term, now_ms } = received;
        let LogStamp {
            index: last_index,
            term: last_term,
        } = last;
        if term > self.hard.term {
            self.follow(term, None, now_ms);
        }
        let granted = self.is_voter(&self.own)
            && term == self.hard.term
            && self
                .hard
                .voted_for
                .as_deref()
                .is_none_or(|vote| vote == from)
            && self.up_to_date(last_index, last_term);
        if granted {
            self.hard.voted_for = Some(from.into());
            self.follow_same_term(None, now_ms);
        }
        self.send(from, Message::Vote { granted }, effects);
    }

    pub(super) fn receive_vote(
        &mut self,
        received: Received<'_>,
        granted: bool,
        effects: &mut Vec<Effect>,
    ) -> Result<()> {
        let Received { from, term, now_ms } = received;
        if term > self.hard.term {
            self.follow(term, None, now_ms);
        } else if term == self.hard.term && granted {
            let votes = match &mut self.role {
                Role::Candidate { votes } => {
                    votes.insert(from.into());
                    Some(votes.clone())
                }
                _ => None,
            };
            if votes
                .as_ref()
                .is_some_and(|votes| self.configuration().quorum(votes))
            {
                self.become_leader(now_ms, effects)?;
            }
        }
        Ok(())
    }
}
