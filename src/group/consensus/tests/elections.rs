//! Election, leadership, partition and barrier scenarios.

use super::super::{Configuration, Effect, Entry, MAX_PENDING, Message, Rpc};
use super::{Cluster, key};
use std::collections::BTreeSet;

#[test]
fn a_majority_elects_a_replacement_and_the_old_coordinator_rejoins_without_rollback() {
    let mut cluster = Cluster::new(3);
    let old = cluster.elect();
    cluster.propose(&old, b"before handover");
    cluster.until(|cluster| {
        cluster
            .enabled
            .iter()
            .all(|own| cluster.data(own) == b"before handover")
    });
    cluster.enabled.remove(&old);
    let replacement = cluster.elect();
    assert_ne!(replacement, old);
    cluster.propose(&replacement, b"after handover");
    cluster.restart(&old);
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"after handover")
    });
    assert_eq!(cluster.leader(), Some(replacement));
    assert!(!cluster.nodes[&old].writable());
}

#[test]
fn a_leader_barrier_preserves_an_acknowledged_tail_when_followers_missed_the_commit_notice() {
    let mut cluster = Cluster::new(3);
    let old = cluster.elect();
    cluster.propose(&old, b"acknowledged change");
    assert_eq!(cluster.data(&old), b"acknowledged change");
    assert!(
        cluster
            .nodes
            .iter()
            .any(|(own, node)| { own != &old && node.hard.commit_index < node.last_index() })
    );
    // The old leader has received the quorum acknowledgement and published
    // the change, but has not sent its next commit-index heartbeat.
    cluster.enabled.remove(&old);
    let replacement = cluster.elect();
    assert_ne!(replacement, old);
    cluster.until(|cluster| {
        cluster
            .enabled
            .iter()
            .all(|own| cluster.data(own) == b"acknowledged change")
    });
    assert_eq!(cluster.data(&replacement), b"acknowledged change");
    let history = &cluster.history[&replacement];
    let first = history
        .iter()
        .position(|data| data == b"acknowledged change")
        .unwrap();
    assert!(
        history[first..]
            .iter()
            .all(|data| data == b"acknowledged change")
    );
}

#[test]
fn repeated_elections_with_lost_replication_recover_after_more_than_32_barriers_and_restart() {
    let mut cluster = Cluster::new(3);
    let own = key(1);
    cluster.drop_replication = true;
    let mut restarted_at = 0;
    for _ in 0..6_000 {
        let barriers = cluster.nodes[&own]
            .hard
            .entries
            .iter()
            .filter(|entry| entry.barrier)
            .count();
        if barriers >= MAX_PENDING + 2 {
            break;
        }
        if barriers >= restarted_at + 8 {
            cluster.restart(&own);
            restarted_at = barriers;
        }
        // Other voters receive and durably answer elections, but their
        // replication packets and commit acknowledgements never arrive.
        // Tick only this up-to-date candidate to reproduce the former cap.
        cluster.now += 100;
        let effects = cluster
            .nodes
            .get_mut(&own)
            .unwrap()
            .tick(cluster.now)
            .unwrap();
        cluster.stage(&own, effects);
        cluster.drain();
    }
    assert!(cluster.nodes[&own].hard.entries.len() >= MAX_PENDING + 2);
    assert!(
        cluster.nodes[&own]
            .hard
            .entries
            .iter()
            .all(|entry| entry.barrier && entry.data.is_empty())
    );
    assert_eq!(cluster.nodes[&own].hard.commit_index, 0);
    cluster.nodes[&own].hard.validate().unwrap();
    let retained = cluster.nodes[&own].hard.entries.clone();
    cluster.restart(&own);
    assert_eq!(cluster.nodes[&own].hard.entries, retained);
    cluster.drop_replication = false;
    for _ in 0..300 {
        if cluster.nodes[&own].writable() {
            break;
        }
        cluster.now += 100;
        let effects = cluster
            .nodes
            .get_mut(&own)
            .unwrap()
            .tick(cluster.now)
            .unwrap();
        cluster.stage(&own, effects);
        cluster.drain();
    }
    assert!(cluster.nodes[&own].writable());
    assert!(cluster.nodes[&own].hard.commit_index > MAX_PENDING as u64);
    assert!(cluster.nodes[&own].hard.snapshot_index > 0);
    assert_eq!(cluster.data(&own), b"initial");
    cluster.propose(&own, b"settings after healing");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"settings after healing")
    });
    for node in cluster.nodes.values() {
        node.hard.validate().unwrap();
    }
}

#[test]
fn a_two_computer_workspace_waits_for_both_votes_instead_of_promoting_a_lone_member() {
    let mut cluster = Cluster::new(2);
    let leader = cluster.elect();
    cluster.propose(&leader, b"saved settings");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"saved settings")
    });
    cluster.enabled.remove(&leader);
    for _ in 0..100 {
        cluster.step(100);
    }
    let remaining = cluster.enabled.first().unwrap().clone();
    assert!(cluster.leader().is_none());
    assert!(
        cluster
            .nodes
            .get_mut(&remaining)
            .unwrap()
            .propose(b"unsafe".to_vec(), cluster.now)
            .is_err()
    );
    assert_eq!(cluster.data(&remaining), b"saved settings");
    cluster.restart(&leader);
    let recovered = cluster.elect();
    cluster.propose(&recovered, b"connected again");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"connected again")
    });
}

#[test]
fn votes_survive_restart_and_a_less_current_candidate_cannot_replace_committed_settings() {
    let mut cluster = Cluster::new(3);
    let leader = cluster.elect();
    cluster.propose(&leader, b"committed");
    cluster.until(|cluster| {
        cluster
            .nodes
            .values()
            .all(|node| node.committed().2 == b"committed")
    });
    let own = cluster
        .enabled
        .iter()
        .find(|own| *own != &leader)
        .unwrap()
        .clone();
    let another = cluster
        .enabled
        .iter()
        .find(|peer| *peer != &own && *peer != &leader)
        .unwrap()
        .clone();
    let term = cluster.nodes[&own].hard.term + 1;
    let last_index = cluster.nodes[&own].last_index();
    let last_term = cluster.nodes[&own].last_term();
    let request = Rpc {
        workspace_id: key(1),
        term,
        message: Message::RequestVote {
            last_index,
            last_term,
        },
    };
    let effects = cluster
        .nodes
        .get_mut(&own)
        .unwrap()
        .receive(&leader, request, cluster.now)
        .unwrap();
    cluster.stage(&own, effects);
    cluster.pending.clear();
    assert_eq!(cluster.durable[&own].voted_for.as_ref(), Some(&leader));
    cluster.restart(&own);
    let same_term = Rpc {
        workspace_id: key(1),
        term,
        message: Message::RequestVote {
            last_index,
            last_term,
        },
    };
    let denied = cluster
        .nodes
        .get_mut(&own)
        .unwrap()
        .receive(&another, same_term, cluster.now)
        .unwrap();
    assert!(denied.iter().any(|effect| matches!(
        effect,
        Effect::Send {
            rpc: Rpc {
                message: Message::Vote { granted: false },
                ..
            },
            ..
        }
    )));
    let stale = Rpc {
        workspace_id: key(1),
        term: term + 1,
        message: Message::RequestVote {
            last_index: 0,
            last_term: 0,
        },
    };
    let denied = cluster
        .nodes
        .get_mut(&own)
        .unwrap()
        .receive(&another, stale, cluster.now)
        .unwrap();
    assert!(denied.iter().any(|effect| matches!(
        effect,
        Effect::Send {
            rpc: Rpc {
                message: Message::Vote { granted: false },
                ..
            },
            ..
        }
    )));
    assert_eq!(cluster.data(&own), b"committed");
}

#[test]
fn election_barriers_cannot_carry_data_or_membership_and_legacy_entries_default_to_state() {
    let mut entry = Entry {
        index: 1,
        term: 1,
        barrier: true,
        data: vec![1],
        configuration: None,
    };
    assert!(entry.validate().is_err());
    entry.data.clear();
    entry.configuration = Some(Configuration {
        voters: BTreeSet::from([key(1)]),
        joint: None,
    });
    assert!(entry.validate().is_err());
    entry.barrier = false;
    let mut legacy = serde_json::to_value(&entry).unwrap();
    legacy.as_object_mut().unwrap().remove("barrier");
    let decoded: Entry = serde_json::from_value(legacy).unwrap();
    assert!(!decoded.barrier);
    decoded.validate().unwrap();
}
