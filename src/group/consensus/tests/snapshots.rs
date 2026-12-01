//! Compacted state replication and authenticated directory recovery.

use super::super::{
    Configuration, Effect, Engine, Entry, HEARTBEAT_MS, HardState, Message, Rpc,
    log::COMPACT_ENTRIES,
};
use super::{Cluster, key};
use std::collections::BTreeSet;

#[test]
fn snapshot_compaction_catches_up_a_stopped_member_without_replaying_abandoned_data() {
    let mut cluster = Cluster::new(3);
    let leader = cluster.elect();
    let stopped = cluster
        .enabled
        .iter()
        .find(|own| *own != &leader)
        .unwrap()
        .clone();
    cluster.enabled.remove(&stopped);
    for index in 0..45 {
        cluster.propose(&leader, format!("settings {index}").as_bytes());
        cluster.step(HEARTBEAT_MS);
    }
    assert!(cluster.nodes[&leader].hard.snapshot_index >= COMPACT_ENTRIES);
    cluster.restart(&stopped);
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"settings 44")
    });
    assert!(cluster.nodes[&stopped].hard.snapshot_index > 0);
    for node in cluster.nodes.values() {
        node.hard.validate().unwrap();
    }
}

#[test]
fn catchup_snapshot_keeps_its_data_and_voting_configuration_at_the_same_committed_index() {
    let mut cluster = Cluster::new(3);
    let leader = cluster.elect();
    let stopped = cluster
        .enabled
        .iter()
        .find(|own| *own != &leader)
        .unwrap()
        .clone();
    cluster.enabled.remove(&stopped);
    for index in 0..35 {
        cluster.propose(&leader, format!("old roster {index}").as_bytes());
        cluster.step(HEARTBEAT_MS);
    }
    let peer = key(4);
    let bootstrap = cluster.nodes[&leader].export();
    cluster.nodes.insert(
        peer.clone(),
        Engine::new(peer.clone(), bootstrap.clone(), cluster.now).unwrap(),
    );
    cluster.durable.insert(peer.clone(), bootstrap);
    cluster.enabled.insert(peer.clone());
    let effects = cluster
        .nodes
        .get_mut(&leader)
        .unwrap()
        .begin_add(peer, b"four-member roster".to_vec(), cluster.now)
        .unwrap();
    cluster.stage(&leader, effects);
    cluster.drain();
    cluster.until(|cluster| !cluster.nodes[&leader].busy());
    assert!(cluster.nodes[&leader].hard.snapshot_index < cluster.nodes[&leader].hard.commit_index);
    let frontier = cluster.nodes[&leader].hard.commit_index;
    cluster.restart(&stopped);
    cluster.until(|cluster| cluster.data(&stopped) == b"four-member roster");
    assert_eq!(cluster.nodes[&stopped].hard.snapshot_index, frontier);
    assert_eq!(cluster.nodes[&stopped].hard.configuration.voters.len(), 4);
    assert!(cluster.nodes[&stopped].hard.configuration.joint.is_none());
    cluster.nodes[&stopped].hard.validate().unwrap();
}

#[test]
fn trusted_directory_catchup_preserves_the_local_vote_and_admits_a_previously_unknown_leader() {
    let mut local = HardState::bootstrap(
        key(1),
        BTreeSet::from([key(1), key(2), key(3)]),
        b"old roster".to_vec(),
    )
    .unwrap();
    local.term = 7;
    local.voted_for = Some(key(2));
    local.snapshot_index = 5;
    local.snapshot_term = 6;
    local.commit_index = 5;
    local.entries.push(Entry {
        index: 6,
        term: 7,
        barrier: false,
        data: b"uncommitted tail".to_vec(),
        configuration: None,
    });
    let mut node = Engine::new(key(3), local, 0).unwrap();
    let unknown = Rpc {
        workspace_id: key(1),
        term: 8,
        message: Message::RequestVote {
            last_index: 10,
            last_term: 7,
        },
    };
    assert!(node.receive(&key(4), unknown.clone(), 0).is_err());
    assert_eq!(node.hard.term, 7);
    let image = HardState {
        workspace_id: key(1),
        term: 7,
        voted_for: None,
        configuration: Configuration {
            voters: BTreeSet::from([key(1), key(2), key(3), key(4)]),
            joint: None,
        },
        learners: BTreeSet::new(),
        snapshot_index: 10,
        snapshot_term: 7,
        snapshot: b"new committed roster".to_vec(),
        commit_index: 10,
        entries: Vec::new(),
    };
    let effects = node.catch_up(&key(1), image.clone(), 1).unwrap();
    assert_eq!(node.hard.voted_for, Some(key(2)));
    assert_eq!(node.hard.term, 7);
    assert!(node.hard.entries.is_empty());
    assert!(node.leader().is_none() && !node.writable());
    assert!(node.voters().contains(&key(4)));
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Committed { data, index: 10, .. } if data == b"new committed roster")));
    let before = node.hard.clone();
    let mut conflicting = image;
    conflicting.snapshot = b"conflicting data".to_vec();
    assert!(node.catch_up(&key(1), conflicting, 2).is_err());
    assert_eq!(node.hard, before);
    let effects = node.receive(&key(4), unknown, 3).unwrap();
    assert!(effects.iter().any(|effect| matches!(
        effect,
        Effect::Send {
            rpc: Rpc {
                message: Message::Vote { granted: true },
                ..
            },
            ..
        }
    )));
    assert_eq!(node.hard.voted_for, Some(key(4)));
    assert_eq!(node.hard.term, 8);
}

#[test]
fn a_directory_at_a_barrier_index_preserves_a_later_durable_state_entry() {
    let voters = BTreeSet::from([key(1), key(2), key(3)]);
    let mut hard = HardState::bootstrap(key(1), voters.clone(), b"old settings".to_vec()).unwrap();
    hard.term = 7;
    hard.voted_for = Some(key(2));
    hard.snapshot_index = 5;
    hard.snapshot_term = 5;
    hard.commit_index = 5;
    hard.entries = vec![
        Entry {
            index: 6,
            term: 6,
            barrier: false,
            data: b"acknowledged settings".to_vec(),
            configuration: None,
        },
        Entry {
            index: 7,
            term: 6,
            barrier: true,
            data: Vec::new(),
            configuration: None,
        },
        Entry {
            index: 8,
            term: 7,
            barrier: false,
            data: b"later acknowledged settings".to_vec(),
            configuration: None,
        },
    ];
    let retained = hard.entries[2].clone();
    let mut node = Engine::new(key(3), hard, 0).unwrap();
    let image = HardState {
        workspace_id: key(1),
        term: 7,
        voted_for: None,
        configuration: Configuration {
            voters,
            joint: None,
        },
        learners: BTreeSet::new(),
        snapshot_index: 7,
        snapshot_term: 6,
        snapshot: b"acknowledged settings".to_vec(),
        commit_index: 7,
        entries: Vec::new(),
    };
    node.catch_up(&key(1), image, 1).unwrap();
    assert_eq!(node.hard.entries, vec![retained]);
    assert_eq!(node.committed().2, b"acknowledged settings");
    assert_eq!(node.hard.voted_for, Some(key(2)));
    let restarted = Engine::new(key(3), node.hard.clone(), 0).unwrap();
    assert_eq!(
        restarted.hard.entries[0].data,
        b"later acknowledged settings"
    );
    restarted.hard.validate().unwrap();
}
