//! Deterministic workspace consensus simulation fixtures.

mod elections;
mod membership;
mod partitions;
mod replication;
mod snapshots;

use super::{Effect, Engine, HardState, Message};
use crate::group::model::Key;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn key(index: usize) -> Key {
    format!("{index:064x}")
}

struct Cluster {
    nodes: BTreeMap<Key, Engine>,
    durable: BTreeMap<Key, HardState>,
    enabled: BTreeSet<Key>,
    blocked: BTreeSet<(Key, Key)>,
    pending: VecDeque<(Key, Effect)>,
    history: BTreeMap<Key, Vec<Vec<u8>>>,
    now: u64,
    drop_replication: bool,
}

impl Cluster {
    fn new(count: usize) -> Self {
        let voters = (1..=count).map(key).collect::<BTreeSet<_>>();
        let hard = HardState::bootstrap(key(1), voters.clone(), b"initial".to_vec()).unwrap();
        Self {
            nodes: voters
                .iter()
                .map(|own| {
                    (
                        own.clone(),
                        Engine::new(own.clone(), hard.clone(), 0).unwrap(),
                    )
                })
                .collect(),
            durable: voters
                .iter()
                .map(|own| (own.clone(), hard.clone()))
                .collect(),
            enabled: voters,
            blocked: BTreeSet::new(),
            pending: VecDeque::new(),
            history: BTreeMap::new(),
            now: 0,
            drop_replication: false,
        }
    }

    fn stage(&mut self, from: &str, effects: Vec<Effect>) {
        // This is the integration contract: durable state precedes every
        // packet, vote acknowledgement, commit, and native authorization.
        let hard = self.nodes[from].hard_state().clone();
        hard.validate().unwrap();
        self.durable.insert(from.into(), hard);
        self.pending
            .extend(effects.into_iter().map(|effect| (from.into(), effect)));
    }

    fn drain(&mut self) {
        let mut delivered = 0;
        while let Some((from, effect)) = self.pending.pop_front() {
            delivered += 1;
            assert!(
                delivered < 20_000,
                "A replication reply created an unbounded message loop"
            );
            match effect {
                Effect::Send { target, rpc } => {
                    if self.drop_replication
                        && matches!(
                            &rpc.message,
                            Message::Append { .. } | Message::Snapshot { .. }
                        )
                    {
                        continue;
                    }
                    if self.enabled.contains(&from)
                        && !self.nodes[&from].removed()
                        && self.enabled.contains(&target)
                        && self.nodes[&target].members().contains(&from)
                        && !self.blocked.contains(&(from.clone(), target.clone()))
                    {
                        let effects = self
                            .nodes
                            .get_mut(&target)
                            .unwrap()
                            .receive(&from, rpc, self.now)
                            .unwrap();
                        self.stage(&target, effects);
                    }
                }
                Effect::Committed { data, .. } => self.history.entry(from).or_default().push(data),
                Effect::Leadership { .. } => {}
            }
        }
    }

    fn step(&mut self, delta: u64) {
        self.now += delta;
        for own in self.enabled.clone() {
            let effects = self.nodes.get_mut(&own).unwrap().tick(self.now).unwrap();
            self.stage(&own, effects);
        }
        self.drain();
    }

    fn until(&mut self, condition: impl Fn(&Self) -> bool) {
        for _ in 0..300 {
            if condition(self) {
                return;
            }
            self.step(100);
        }
        panic!(
            "Consensus did not settle: {:?}",
            self.nodes
                .iter()
                .map(|(key, node)| (
                    key,
                    node.leader(),
                    node.writable(),
                    node.hard.term,
                    node.hard.commit_index,
                    node.last_index()
                ))
                .collect::<Vec<_>>()
        );
    }

    fn leader(&self) -> Option<Key> {
        let leaders = self
            .enabled
            .iter()
            .filter(|key| self.nodes[*key].writable())
            .cloned()
            .collect::<Vec<_>>();
        assert!(
            leaders.len() <= 1,
            "Two writable coordinators survived in one connected simulation"
        );
        leaders.first().cloned()
    }

    fn elect(&mut self) -> Key {
        self.until(|cluster| cluster.leader().is_some());
        self.leader().unwrap()
    }

    fn propose(&mut self, leader: &str, data: &[u8]) {
        self.until(|cluster| !cluster.nodes[leader].busy());
        let effects = self
            .nodes
            .get_mut(leader)
            .unwrap()
            .propose(data.to_vec(), self.now)
            .unwrap();
        self.stage(leader, effects);
        self.drain();
    }

    fn restart(&mut self, own: &str) {
        let persisted = self.durable[own].clone();
        self.nodes.insert(
            own.into(),
            Engine::new(own.into(), persisted, self.now).unwrap(),
        );
        self.enabled.insert(own.into());
    }

    fn data(&self, own: &str) -> &[u8] {
        self.nodes[own].committed().2
    }
}
