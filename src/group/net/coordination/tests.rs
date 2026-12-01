use super::{
    Control,
    validation::{restore_workspace, validate_image, validate_rpc_data},
};
use crate::{
    config,
    group::{
        consensus::{Effect, Engine, Entry, HardState, Message, Rpc},
        model::{self, Authority, Workspace},
        net::{
            Action, connection::Internal, framing::MAX_PACKET, protocol::Packet, service::Notify,
            tests::synthetic_session,
        },
    },
};
use eframe::egui;
use std::{path::PathBuf, sync::mpsc, time::Instant};
use tokio::sync::mpsc as queue;

fn test_control(state: Workspace) -> Control {
    let own = state.hub.clone();
    let local = state.members[&own].clone();
    let (events, _) = mpsc::channel();
    let (incoming, _) = queue::channel(8);
    Control {
        own: own.clone(),
        dir: PathBuf::new(),
        identity: config::Identity {
            private: [0; 32],
            public: [0; 32],
        },
        local: local.clone(),
        canonical: state.clone(),
        visible: state,
        observed: [(own, local)].into(),
        locations: Default::default(),
        engine: None,
        saved: None,
        admission: None,
        links: Default::default(),
        internal: Internal {
            sender: incoming,
            dialing: Default::default(),
        },
        notify: Notify {
            events,
            snapshot: Default::default(),
            clipboard: Default::default(),
            ctx: egui::Context::default(),
        },
        receipts: Default::default(),
        actions: Default::default(),
        additions: Default::default(),
        joining: None,
        last_coordination: None,
        clock: Instant::now(),
        connected_once: true,
        state_dirty: true,
        auto_dirty: true,
        directory_snapshot: Default::default(),
        last_reconnect: Default::default(),
        fail_commit_persist: false,
    }
}

#[test]
fn directory_retries_only_blocked_sessions_with_current_addresses() {
    let mut control = test_control(model::tests::fixture(4));
    let peers = control
        .canonical
        .members
        .keys()
        .filter(|key| *key != &control.own)
        .cloned()
        .collect::<Vec<_>>();
    let blocked = &peers[0];
    let healthy = &peers[1];
    let offline = &peers[2];
    let (blocked_link, mut blocked_queue) = synthetic_session(3);
    blocked_link.commands.try_send(Packet::Ping).unwrap();
    assert!(
        control
            .links
            .install(blocked.clone(), blocked_link)
            .unwrap()
    );
    let (healthy_link, mut healthy_queue) = synthetic_session(1);
    assert!(
        control
            .links
            .install(healthy.clone(), healthy_link)
            .unwrap()
    );
    let directory = |queue: &mut queue::Receiver<Packet>| {
        let Packet::Directory(locations) = queue.try_recv().unwrap() else {
            panic!("Expected a workspace address directory");
        };
        locations
    };

    control.directory();
    let mut expected = directory(&mut healthy_queue);
    assert_eq!(expected.len(), 3);
    assert!(!expected.contains_key(offline));
    control.directory();
    assert!(healthy_queue.try_recv().is_err());

    // Supersede the first map while the other link is still blocked.
    let new_address = "192.0.2.2:45880".parse().unwrap();
    control.locations.insert(healthy.clone(), new_address);
    expected.insert(healthy.clone(), new_address);
    control.directory();
    assert_eq!(directory(&mut healthy_queue), expected);
    assert!(matches!(blocked_queue.try_recv().unwrap(), Packet::Ping));

    control.directory();
    assert_eq!(directory(&mut blocked_queue), expected);
    assert!(healthy_queue.try_recv().is_err());

    // The authenticated replacement has its own queue, even at the
    // same address. Neither the other peer nor the retired link retries.
    let (replacement, mut replacement_queue) = synthetic_session(2);
    assert!(control.links.install(blocked.clone(), replacement).unwrap());
    control.directory();
    assert_eq!(directory(&mut replacement_queue), expected);
    assert!(blocked_queue.try_recv().is_err());
    assert!(healthy_queue.try_recv().is_err());
}

#[test]
fn restart_recovers_the_committed_authority_without_electing_a_coordinator() {
    let legacy = model::tests::fixture(3);
    let own = legacy.hub.clone();
    let genesis = HardState::bootstrap(
        own.clone(),
        legacy.members.keys().cloned().collect(),
        serde_json::to_vec(&legacy).unwrap(),
    )
    .unwrap();
    let uncommitted = Engine::new(own.clone(), genesis.clone(), 0).unwrap();
    assert_eq!(restore_workspace(&uncommitted).unwrap(), legacy);

    let mut expected = legacy;
    expected.authority = Some(Authority {
        workspace_id: own.clone(),
        term: 1,
        index: 1,
    });
    for compacted in [false, true] {
        let mut hard = genesis.clone();
        hard.term = 2;
        hard.commit_index = 1;
        if compacted {
            hard.snapshot_index = 1;
            hard.snapshot_term = 1;
        } else {
            hard.entries.push(Entry {
                index: 1,
                term: 1,
                barrier: true,
                data: Vec::new(),
                configuration: None,
            });
        }
        let restarted = Engine::new(own.clone(), hard, 0).unwrap();
        assert_eq!(restore_workspace(&restarted).unwrap(), expected);
        assert!(restarted.leader().is_none());
        assert!(!restarted.writable());
    }
}

#[test]
fn approved_queued_observation_waits_for_prior_membership_without_gaining_authority() {
    let all = model::tests::fixture(4);
    let keys = all.members.keys().cloned().collect::<Vec<_>>();
    let own = keys[0].clone();
    let mut initial = all.clone();
    initial.members.retain(|key, _| key == &own);
    let mut engine = Engine::new(
        own.clone(),
        HardState::bootstrap(
            own.clone(),
            [own.clone()].into(),
            serde_json::to_vec(&initial).unwrap(),
        )
        .unwrap(),
        0,
    )
    .unwrap();
    engine.tick(0).unwrap();
    let mut admitted = all.clone();
    admitted.members.retain(|key, _| keys[..2].contains(key));
    admitted.revision += 1;
    engine
        .begin_add(keys[1].clone(), serde_json::to_vec(&admitted).unwrap(), 1)
        .unwrap();
    engine
        .receive(
            &keys[1],
            Rpc {
                workspace_id: own.clone(),
                term: engine.hard_state().term,
                message: Message::Appended {
                    probe: 1,
                    success: true,
                    matched: 2,
                    conflict: 0,
                },
            },
            2,
        )
        .unwrap();
    assert_eq!(engine.committed().0, 2);
    assert!(engine.hard_state().configuration.joint.is_some());
    assert!(engine.busy(), "The prior admission has not finalized");
    let mut control = test_control(admitted);
    control.engine = Some(engine);
    control.additions.push_back(all.members[&keys[2]].clone());
    let mut observation = all.members[&keys[2]].clone();
    observation.node.name = "Approved pending computer".into();
    control
        .packet(&keys[2], Packet::Observation(Box::new(observation)))
        .unwrap();
    control.refresh().unwrap();
    assert!(control.observed.contains_key(&keys[2]));
    assert!(!control.trusted().contains(&keys[2]));
    assert!(!control.canonical.members.contains_key(&keys[2]));
    assert!(!control.visible.members.contains_key(&keys[2]));
    assert_eq!(control.engine.as_ref().unwrap().committed().0, 2);
    assert!(control.action(&keys[2], Action::ReturnInput).is_err());
    assert!(
        control
            .packet(
                &keys[2],
                Packet::Observation(Box::new(all.members[&keys[3]].clone()))
            )
            .is_err()
    );
    assert!(
        control
            .packet(
                &keys[3],
                Packet::Observation(Box::new(all.members[&keys[3]].clone()))
            )
            .is_err()
    );
}

#[test]
fn maximum_prefix_and_pending_admission_fit_separate_workspace_packets() {
    let own = format!("{:064x}", 1);
    let learner = format!("{:064x}", 2);
    let prefix = vec![b'a'; 8 * 1024 * 1024];
    let pending = vec![b'b'; 8 * 1024 * 1024];
    let hard = HardState::bootstrap(own.clone(), [own.clone()].into(), prefix).unwrap();
    let mut holder = Engine::new(own.clone(), hard, 0).unwrap();
    holder.tick(0).unwrap();
    assert!(holder.writable());
    let image = holder.export();
    let mut recipient = Engine::new(learner.clone(), image.clone(), 0).unwrap();
    holder.begin_add(learner, pending, 1).unwrap();
    let seed = holder.export_pending_joint().unwrap();
    for packet in [
        Packet::Bootstrap(Box::new(image)),
        Packet::Consensus(seed.clone()),
    ] {
        let size = serde_json::to_vec(&packet).unwrap().len();
        assert!(size > 8 * 1024 * 1024);
        assert!(
            size <= MAX_PACKET,
            "An accepted payload cannot cross the wire"
        );
    }
    let effects = recipient.receive(&own, seed, 1).unwrap();
    assert!(effects.is_empty());
    assert_eq!(recipient.committed().0, 1);
    recipient.hard_state().validate().unwrap();
}

#[test]
fn replicated_workspace_validation_rejects_poisoned_payloads_before_log_changes() {
    let state = model::tests::fixture(3);
    let own = state.hub.clone();
    let peer = state
        .members
        .keys()
        .find(|key| *key != &own)
        .unwrap()
        .clone();
    let data = serde_json::to_vec(&state).unwrap();
    let hard = HardState::bootstrap(
        own.clone(),
        state.members.keys().cloned().collect(),
        data.clone(),
    )
    .unwrap();
    let mut engine = Engine::new(own.clone(), hard, 0).unwrap();
    let before = engine.hard_state().clone();
    let rpc = |data| Rpc {
        workspace_id: own.clone(),
        term: 1,
        message: Message::Append {
            prev_index: 0,
            prev_term: 0,
            entries: vec![Entry {
                index: 1,
                term: 1,
                data,
                configuration: None,
                barrier: false,
            }],
            leader_commit: 1,
        },
    };
    for invalid in [b"{".to_vec(), {
        let mut missing = state.clone();
        let key = missing.members.keys().next_back().unwrap().clone();
        missing.members.remove(&key);
        serde_json::to_vec(&missing).unwrap()
    }] {
        assert!(validate_rpc_data(&engine, &rpc(invalid)).is_err());
        assert_eq!(engine.hard_state(), &before);
    }
    let valid = rpc(data);
    validate_rpc_data(&engine, &valid).unwrap();
    let effects = engine.receive(&peer, valid, 1).unwrap();
    assert!(
        effects
            .iter()
            .any(|effect| matches!(effect, Effect::Committed { index: 1, .. }))
    );
    engine.hard_state().validate().unwrap();
    let mut poisoned_image = engine.export();
    poisoned_image.snapshot = b"{".to_vec();
    assert!(validate_image(&poisoned_image).is_err());
    assert_eq!(engine.committed().0, 1);
}
