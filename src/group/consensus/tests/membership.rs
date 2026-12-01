//! Joint voting and interrupted admissions.

use super::super::{ELECTION_MAX_MS, Engine, Entry, Message, Rpc};
use super::{Cluster, key};
use crate::group::model::Key;
use std::collections::BTreeSet;

#[test]
fn removal_commits_with_both_majorities_and_survives_restart() {
    let mut cluster = Cluster::new(3);
    cluster.until(|cluster| cluster.nodes.values().any(Engine::writable));
    let leader = cluster
        .nodes
        .iter()
        .find(|(_, engine)| engine.writable())
        .unwrap()
        .0
        .clone();
    let retired = cluster
        .nodes
        .keys()
        .find(|key| **key != leader)
        .unwrap()
        .clone();
    cluster.enabled.remove(&retired);
    let effects = cluster
        .nodes
        .get_mut(&leader)
        .unwrap()
        .begin_remove(&retired, b"removed".to_vec(), cluster.now)
        .unwrap();
    cluster.stage(&leader, effects);
    cluster.drain();
    cluster.until(|cluster| {
        cluster.enabled.iter().all(|key| {
            let node = &cluster.nodes[key];
            node.hard.configuration.joint.is_none() && !node.voters().contains(&retired)
        })
    });
    cluster.restart(&leader);
    assert_eq!(cluster.data(&leader), b"removed");
    assert!(!cluster.nodes[&leader].members().contains(&retired));
}

#[test]
fn removing_a_peer_from_a_pair_finishes_with_one_voter() {
    let mut cluster = Cluster::new(2);
    cluster.until(|cluster| cluster.nodes.values().any(Engine::writable));
    let leader = cluster
        .nodes
        .iter()
        .find(|(_, engine)| engine.writable())
        .unwrap()
        .0
        .clone();
    let retired = cluster
        .nodes
        .keys()
        .find(|key| **key != leader)
        .unwrap()
        .clone();
    let effects = cluster
        .nodes
        .get_mut(&leader)
        .unwrap()
        .begin_remove(&retired, b"single".to_vec(), cluster.now)
        .unwrap();
    cluster.stage(&leader, effects);
    cluster.drain();
    assert!(!cluster.nodes[&leader].busy());
    assert!(cluster.nodes[&retired].removed());
    assert_eq!(
        cluster.nodes[&leader].voters(),
        BTreeSet::from([leader.clone()])
    );
    assert_eq!(cluster.data(&leader), b"single");
}

#[test]
fn adding_a_member_uses_old_and_new_majorities_before_finalizing() {
    let mut cluster = Cluster::new(1);
    let leader = cluster.elect();
    let peer = key(2);
    let bootstrap = cluster.nodes[&leader].export();
    assert!(bootstrap.voted_for.is_none());
    assert!(bootstrap.entries.is_empty());
    let learner = Engine::new(peer.clone(), bootstrap.clone(), cluster.now).unwrap();
    assert!(!learner.is_voter(&peer));
    cluster.nodes.insert(peer.clone(), learner);
    cluster.durable.insert(peer.clone(), bootstrap);
    cluster.enabled.insert(peer.clone());
    cluster.blocked.insert((peer.clone(), leader.clone()));
    cluster.blocked.insert((leader.clone(), peer.clone()));
    let effects = cluster
        .nodes
        .get_mut(&leader)
        .unwrap()
        .begin_add(peer.clone(), b"two members".to_vec(), cluster.now)
        .unwrap();
    cluster.stage(&leader, effects);
    cluster.drain();
    assert_eq!(cluster.data(&leader), b"initial");
    assert!(cluster.nodes[&leader].busy());
    assert!(cluster.nodes[&leader].configuration().joint.is_some());
    for _ in 0..(ELECTION_MAX_MS / 100 + 5) {
        cluster.step(100);
    }
    assert_eq!(cluster.leader(), Some(leader.clone()));
    assert_eq!(cluster.data(&leader), b"initial");
    assert!(cluster.nodes[&leader].busy());
    assert!(
        cluster
            .nodes
            .get_mut(&leader)
            .unwrap()
            .propose(b"must wait for admission".to_vec(), cluster.now)
            .is_err()
    );
    assert!(!cluster.nodes[&peer].is_voter(&peer));
    cluster.blocked.clear();
    cluster.until(|cluster| {
        cluster.nodes.values().all(|node| {
            node.committed().2 == b"two members" && node.hard.configuration.joint.is_none()
        }) && !cluster.nodes[&leader].busy()
    });
    assert!(
        cluster
            .nodes
            .values()
            .all(|node| node.voters() == BTreeSet::from([key(1), key(2)]))
    );
    cluster.propose(&leader, b"both may edit");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"both may edit")
    });
}

fn admission_lost_before_first_joint_delivery() -> (Cluster, Key, Key, Rpc) {
    let mut cluster = Cluster::new(1);
    let leader = cluster.elect();
    let learner = key(2);
    let image = cluster.nodes[&leader].export();
    cluster.nodes.insert(
        learner.clone(),
        Engine::new(learner.clone(), image.clone(), cluster.now).unwrap(),
    );
    cluster.durable.insert(learner.clone(), image);
    cluster.enabled.insert(learner.clone());
    cluster.blocked.insert((leader.clone(), learner.clone()));
    cluster.blocked.insert((learner.clone(), leader.clone()));
    let effects = cluster
        .nodes
        .get_mut(&leader)
        .unwrap()
        .begin_add(learner.clone(), b"two members".to_vec(), cluster.now)
        .unwrap();
    cluster.stage(&leader, effects);
    cluster.drain();
    let seed = cluster.nodes[&leader].export_pending_joint().unwrap();
    (cluster, leader, learner, seed)
}

#[test]
fn a_pending_joint_seed_recovers_restart_before_the_learners_first_entry_delivery() {
    let (mut cluster, leader, learner, seed) = admission_lost_before_first_joint_delivery();
    assert_eq!(cluster.nodes[&leader].hard.commit_index, 1);
    assert_eq!(cluster.nodes[&leader].last_index(), 2);
    assert!(!cluster.nodes[&learner].is_voter(&learner));
    assert_eq!(cluster.data(&learner), b"initial");
    cluster.restart(&leader);
    assert!(cluster.nodes[&leader].leader().is_none());
    cluster.blocked.clear();

    // The authenticated committed directory precedes its one pending
    // admission seed. Neither can publish the learner's membership yet.
    let directory = cluster.nodes[&leader].export();
    let effects = cluster
        .nodes
        .get_mut(&learner)
        .unwrap()
        .catch_up(&leader, directory, cluster.now)
        .unwrap();
    cluster.stage(&learner, effects);
    let before = cluster.nodes[&learner].hard.clone();
    let election_at = cluster.nodes[&learner].election_at;
    let encoded = serde_json::to_vec(&seed).unwrap();
    let decoded = serde_json::from_slice(&encoded).unwrap();
    let effects = cluster
        .nodes
        .get_mut(&learner)
        .unwrap()
        .receive(&leader, decoded, cluster.now)
        .unwrap();
    assert!(effects.is_empty());
    assert_eq!(cluster.nodes[&learner].hard.term, before.term);
    assert_eq!(cluster.nodes[&learner].hard.voted_for, before.voted_for);
    assert_eq!(
        cluster.nodes[&learner].hard.commit_index,
        before.commit_index
    );
    assert_eq!(cluster.nodes[&learner].election_at, election_at);
    assert!(cluster.nodes[&learner].leader().is_none());
    assert!(cluster.nodes[&learner].is_voter(&learner));
    assert_eq!(cluster.data(&learner), b"initial");
    cluster.stage(&learner, effects);
    cluster.restart(&learner);
    cluster.until(|cluster| {
        cluster.nodes.values().all(|node| {
            node.committed().2 == b"two members" && node.hard.configuration.joint.is_none()
        }) && cluster.leader().is_some()
    });
    let elected = cluster.leader().unwrap();
    cluster.propose(&elected, b"settings after admission recovery");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"settings after admission recovery")
    });
    assert!(
        cluster
            .nodes
            .values()
            .all(|node| node.export_pending_joint().is_none())
    );
    let before = cluster.nodes[&learner].hard.clone();
    let status = cluster.nodes[&learner].status();
    assert!(
        cluster
            .nodes
            .get_mut(&learner)
            .unwrap()
            .receive(&leader, seed, cluster.now)
            .unwrap()
            .is_empty()
    );
    assert_eq!(cluster.nodes[&learner].hard, before);
    assert_eq!(cluster.nodes[&learner].status(), status);
}

#[test]
fn membership_seeds_reject_rebinding_and_conflicts_and_preserve_matching_durable_tails() {
    let (cluster, leader, learner, seed) = admission_lost_before_first_joint_delivery();
    let image = cluster.nodes[&learner].hard.clone();
    let mutations: [fn(&mut Rpc); 5] = [
        |rpc| {
            if let Message::StageJoint { recipient, .. } = &mut rpc.message {
                *recipient = key(3);
            }
        },
        |rpc| {
            if let Message::StageJoint { prev_digest, .. } = &mut rpc.message {
                *prev_digest = [255; 32];
            }
        },
        |rpc| {
            if let Message::StageJoint {
                prev_configuration, ..
            } = &mut rpc.message
            {
                prev_configuration.voters.insert(key(3));
            }
        },
        |rpc| {
            if let Message::StageJoint { entry, .. } = &mut rpc.message {
                entry.index += 1;
            }
        },
        |rpc| {
            if let Message::StageJoint { entry, .. } = &mut rpc.message {
                entry.term += 1;
                rpc.term = entry.term;
            }
        },
    ];
    for mutate in mutations {
        let mut node = Engine::new(learner.clone(), image.clone(), 0).unwrap();
        let before = node.hard.clone();
        let mut invalid = seed.clone();
        mutate(&mut invalid);
        assert!(node.receive(&leader, invalid, 0).is_err());
        assert_eq!(node.hard, before);
        node.hard.validate().unwrap();
    }
    let mut node = Engine::new(learner.clone(), image, 0).unwrap();
    node.receive(&leader, seed.clone(), 0).unwrap();
    let mut persisted = node.hard.clone();
    persisted.term = 3;
    persisted.voted_for = Some(leader.clone());
    persisted.entries.push(Entry {
        index: 3,
        term: 2,
        barrier: true,
        data: Vec::new(),
        configuration: None,
    });
    let mut restarted = Engine::new(learner, persisted.clone(), 0).unwrap();
    let election_at = restarted.election_at;
    assert!(
        restarted
            .receive(&leader, seed.clone(), 0)
            .unwrap()
            .is_empty()
    );
    assert_eq!(restarted.hard, persisted);
    assert_eq!(restarted.election_at, election_at);
    let mut conflicting = seed;
    if let Message::StageJoint { entry, .. } = &mut conflicting.message {
        entry.data = b"a different uncommitted admission".to_vec();
    }
    assert!(restarted.receive(&leader, conflicting, 0).is_err());
    assert_eq!(restarted.hard, persisted);
    restarted.hard.validate().unwrap();

    // A newer committed old-roster state may have superseded admission
    // before this learner received the delayed seed. It must not re-arm it.
    let mut superseded = cluster.nodes[&key(2)].hard.clone();
    superseded.term = 2;
    superseded.snapshot_index = 2;
    superseded.snapshot_term = 2;
    superseded.commit_index = 2;
    superseded.snapshot = b"newer old-roster settings".to_vec();
    let mut node = Engine::new(key(2), superseded.clone(), 0).unwrap();
    let stale = cluster.nodes[&leader].export_pending_joint().unwrap();
    assert!(node.receive(&leader, stale, 0).unwrap().is_empty());
    assert_eq!(node.hard, superseded);
    assert!(!node.is_voter(&key(2)));
}
