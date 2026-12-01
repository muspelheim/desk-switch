//! Exercises authenticated links and recovery without native device workers.

use super::{
    Action, Event, Service,
    actions::UpdateReceipts,
    connection::{
        Internal, WorkspaceProtocolMismatch, canonical_address, closure_event,
        retryable_connection_error, setup,
    },
    framing::{AUTH, MAX_PACKET},
    links::{Links, MAX_RETIRED_PER_PEER, Session, broadcast, close_session},
    protocol::{Intent, Packet, clipboard_data},
    service::Command,
    storage::{load, save},
};
use crate::{
    config,
    group::model::{self, Member, Workspace},
    workspace,
};
use eframe::egui;
use std::{
    collections::BTreeMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};
use tokio::{
    io::AsyncReadExt,
    net::{TcpListener, TcpStream},
    sync::mpsc as queue,
    time::timeout,
};

include!("reconnect_tests.rs");
include!("failover_tests.rs");

fn remove_test_root(root: &Path) {
    // Service shutdown is asynchronous on Windows; a late handle can keep
    // the temp directory non-empty briefly.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match std::fs::remove_dir_all(root) {
            Ok(()) => break,
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(error) => {
                eprintln!("could not remove {}: {error}", root.display());
                break;
            }
        }
    }
}

pub(super) fn synthetic_session(generation: u8) -> (Session, queue::Receiver<Packet>) {
    let (commands, receive) = queue::channel(1);
    let (clipboard, _clips) = tokio::sync::watch::channel(None);
    let (snapshot, _snapshots) = tokio::sync::watch::channel(None);
    (
        Session {
            generation: [generation; 32],
            commands,
            clipboard,
            snapshot,
            directory_queued: false,
        },
        receive,
    )
}

#[tokio::test]
async fn remote_first_upgrade_sends_no_workspace_frame_to_protocol_two() {
    let root = std::env::temp_dir().join(format!(
        "desk-switch-workspace-protocol-{}",
        std::process::id()
    ));
    let new_identity = config::create_identity(&root.join("new")).unwrap();
    let old_identity = config::create_identity(&root.join("old")).unwrap();
    for new_outgoing in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (client, accepted) = tokio::join!(TcpStream::connect(address), listener.accept());
        let (new, old) = if new_outgoing {
            (client.unwrap(), accepted.unwrap().0)
        } else {
            (accepted.unwrap().0, client.unwrap())
        };
        let (new, old) = tokio::join!(
            workspace::net::authenticate(
                new,
                &new_identity,
                "Updated computer",
                new_outgoing,
                None,
                model::PORT
            ),
            workspace::net::authenticate(
                old,
                &old_identity,
                "Older computer",
                !new_outgoing,
                None,
                model::PORT
            ),
        );
        let mut new = new.unwrap();
        let mut old = old.unwrap();
        // Reproduce the authenticated metadata from v0.8.1, which had no
        // workspace protocol field and expected a Member in its first frame.
        new.workspace_protocol = None;
        new.version.app = "0.8.1".into();
        let state = model::tests::fixture(2);
        let local = state.members[&state.hub].clone();
        let (sender, _incoming) = queue::channel(1);
        let error = setup(
            new,
            local,
            state,
            Intent::Mesh,
            Internal {
                sender,
                dialing: Default::default(),
            },
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.downcast_ref::<WorkspaceProtocolMismatch>().is_some());
        let mut byte = [0];
        assert_eq!(
            timeout(AUTH, old.stream.read(&mut byte))
                .await
                .unwrap()
                .unwrap(),
            0
        );
    }
    remove_test_root(&root);
}

#[test]
fn handover_keeps_the_old_link_until_the_peer_activates_the_replacement_in_either_event_order() {
    for old_closed_first in [false, true] {
        let mut state = model::tests::fixture(3);
        let own = state.hub.clone();
        let peer = state
            .members
            .keys()
            .find(|key| *key != &own)
            .unwrap()
            .clone();
        let mut links = Links::default();
        let mut receipts = UpdateReceipts::default();
        let (old, old_receive) = synthetic_session(3);
        assert!(links.install(peer.clone(), old).unwrap());
        let (new, new_receive) = synthetic_session(2);
        assert!(links.install(peer.clone(), new).unwrap());
        // The remote end can still be on generation3 while its Ready(2)
        // waits in the event queue. Keeping every old sender prevents a FIN.
        assert!(!old_receive.is_closed());
        if old_closed_first {
            assert!(!close_session(
                &mut links,
                &mut state,
                &mut receipts,
                &own,
                &peer,
                [3; 32]
            ));
        }
        assert!(links.packet(&peer, [2; 32]));
        if !old_closed_first {
            assert!(!close_session(
                &mut links,
                &mut state,
                &mut receipts,
                &own,
                &peer,
                [3; 32]
            ));
        }
        assert!(old_receive.is_closed());
        assert!(!new_receive.is_closed());
        assert!(state.members[&peer].online);
        assert_eq!(links[&peer].generation, [2; 32]);
        assert!(!links.packet(&peer, [3; 32]));
    }
}

#[test]
fn a_real_current_link_failure_is_immediately_offline_and_drops_all_retirees() {
    let mut state = model::tests::fixture(3);
    let own = state.hub.clone();
    let peer = state
        .members
        .keys()
        .find(|key| *key != &own)
        .unwrap()
        .clone();
    let mut links = Links::default();
    let mut receipts = UpdateReceipts::default();
    let (old, old_receive) = synthetic_session(3);
    links.install(peer.clone(), old).unwrap();
    let (new, new_receive) = synthetic_session(2);
    links.install(peer.clone(), new).unwrap();
    assert!(close_session(
        &mut links,
        &mut state,
        &mut receipts,
        &own,
        &peer,
        [2; 32]
    ));
    assert!(!state.members[&peer].online);
    assert!(
        state
            .members
            .iter()
            .filter(|(key, _)| *key != &peer)
            .all(|(_, member)| member.online)
    );
    assert!(old_receive.is_closed() && new_receive.is_closed());
    assert!(!links.contains_key(&peer) && !links.retired.contains_key(&peer));
}

#[test]
fn handover_capacity_preserves_protected_links_and_shutdown_releases_them() {
    let mut links = Links::default();
    let mut receives = Vec::new();
    for generation in (6..=10).rev() {
        let (session, receive) = synthetic_session(generation);
        links.install("peer".into(), session).unwrap();
        receives.push(receive);
    }
    let (overflow, overflow_receive) = synthetic_session(5);
    assert!(links.install("peer".into(), overflow).is_err());
    assert_eq!(links.retired["peer"].len(), MAX_RETIRED_PER_PEER);
    assert!(receives.iter().all(|receive| !receive.is_closed()));
    assert!(overflow_receive.is_closed());
    let (other, other_receive) = synthetic_session(1);
    assert!(links.install("other".into(), other).unwrap());
    links.shutdown();
    assert!(receives.iter().all(queue::Receiver::is_closed) && other_receive.is_closed());
    assert!(links.active.is_empty() && links.retired.is_empty());
}

#[test]
fn single_flight_dial_permit_survives_queueing_and_canonicalizes_unknown_manual_addresses() {
    let (sender, _incoming) = queue::channel(1);
    let internal = Internal {
        sender,
        dialing: Default::default(),
    };
    let address = "192.0.2.1:45880".parse().unwrap();
    let permit = internal.reserve_dial("peer", address).unwrap();
    assert!(
        internal
            .reserve_dial("peer", "192.0.2.2:45880".parse().unwrap())
            .is_none()
    );
    // Ready owns this same permit while queued; finishing authentication
    // must not free the slot before the event loop accepts the candidate.
    let (queued, receive) = mpsc::channel();
    assert!(queued.send(permit).is_ok());
    assert!(internal.reserve_dial("peer", address).is_none());
    drop(receive.recv().unwrap());
    assert!(internal.reserve_dial("peer", address).is_some());
    let manual = internal
        .reserve_dial("", "[::ffff:192.0.2.1]:45880".parse().unwrap())
        .unwrap();
    assert!(internal.reserve_dial("", address).is_none());
    drop(manual);
    assert!(internal.reserve_dial("", address).is_some());
}

#[test]
fn known_peer_socket_closures_reconnect_without_turning_protocol_errors_into_transport_errors() {
    use std::io::{Error, ErrorKind};
    for kind in [
        ErrorKind::UnexpectedEof,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionAborted,
        ErrorKind::BrokenPipe,
        ErrorKind::TimedOut,
        ErrorKind::ConnectionRefused,
        ErrorKind::NetworkUnreachable,
    ] {
        let error =
            anyhow::Error::new(Error::from(kind)).context("Reading the pinned peer's socket");
        assert!(
            matches!(closure_event("peer".into(),true,error),Event::Reconnecting{key,reason} if key=="peer" && !reason.is_empty())
        );
    }
    #[cfg(windows)]
    {
        let reset = Error::from_raw_os_error(10054);
        assert_eq!(reset.kind(), ErrorKind::ConnectionReset);
        assert!(retryable_connection_error(&reset.into()));
    }
    assert!(matches!(
        closure_event(
            "new-peer".into(),
            false,
            Error::from(ErrorKind::ConnectionRefused).into()
        ),
        Event::Error(_)
    ));
    for error in [
        anyhow::Error::new(serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err())
            .context("Reading a complete authenticated packet"),
        anyhow::Error::new(snow::Error::Decrypt).context("Authenticating an encrypted packet"),
        anyhow::anyhow!("Invalid monitor settings"),
        anyhow::anyhow!("unexpected end of file"),
        Error::from(ErrorKind::InvalidData).into(),
        Error::from(ErrorKind::PermissionDenied).into(),
        Error::new(
            ErrorKind::ConnectionReset,
            serde_json::from_slice::<serde_json::Value>(b"{").unwrap_err(),
        )
        .into(),
    ] {
        assert!(
            !retryable_connection_error(&error),
            "A protocol or settings failure was hidden as a reconnect: {error:#}"
        );
        assert!(matches!(
            closure_event("peer".into(), true, error),
            Event::Error(_)
        ));
    }
}

#[tokio::test]
async fn known_peer_timeout_uses_its_typed_elapsed_cause() {
    let elapsed = timeout(Duration::ZERO, std::future::pending::<()>())
        .await
        .unwrap_err();
    let error = anyhow::Error::new(elapsed).context("Waiting for an authenticated peer packet");
    assert!(matches!(
        closure_event("peer".into(), true, error),
        Event::Reconnecting { .. }
    ));
}

#[test]
fn maximum_binary_clipboards_fit_the_wire_limit_and_local_copies_coalesce() {
    use sha2::{Digest, Sha256};
    let bytes = vec![255; 8 * 1024 * 1024];
    let digest = format!("{:x}", Sha256::digest(&bytes));
    for packet in [
        Packet::Action(Action::Clipboard {
            mime: "image/png".into(),
            bytes: bytes.clone(),
            digest: digest.clone(),
        }),
        Packet::Clipboard {
            source: "source".into(),
            mime: "image/png".into(),
            bytes,
            digest,
        },
    ] {
        let encoded = serde_json::to_vec(&packet).unwrap();
        assert!(encoded.len() < MAX_PACKET);
        let decoded: Packet = serde_json::from_slice(&encoded).unwrap();
        let (mime, bytes, digest) = match decoded {
            Packet::Action(Action::Clipboard {
                mime,
                bytes,
                digest,
            })
            | Packet::Clipboard {
                mime,
                bytes,
                digest,
                ..
            } => (mime, bytes, digest),
            _ => panic!("Unexpected clipboard round trip"),
        };
        assert_eq!(bytes.len(), 8 * 1024 * 1024);
        clipboard_data(&mime, &bytes, &digest).unwrap();
    }

    let (commands, mut receive) = queue::channel(1);
    let (_, events) = mpsc::channel();
    let service = Service {
        commands,
        events,
        snapshot: Default::default(),
        clipboard: Default::default(),
        clipboard_commands: Default::default(),
        status_commands: Default::default(),
    };
    service.action(Action::ReturnInput).unwrap();
    for index in 0..100u8 {
        service
            .action(Action::Clipboard {
                mime: "text/plain".into(),
                bytes: vec![index; 1024],
                digest: String::new(),
            })
            .unwrap();
    }
    assert!(
        matches!(receive.try_recv().unwrap(),Command::Action(action) if matches!(*action,Action::ReturnInput))
    );
    assert!(receive.try_recv().is_err());
    assert!(
        matches!(service.clipboard_commands.latest.lock().unwrap().as_ref(),Some(Action::Clipboard{bytes,..}) if bytes==&vec![99;1024])
    );
}

#[test]
fn terminal_monitor_status_survives_full_control_queues_and_snapshot_coalescing() {
    let (commands, mut receive) = queue::channel(1);
    let (_, events) = mpsc::channel();
    let service = Service {
        commands,
        events,
        snapshot: Default::default(),
        clipboard: Default::default(),
        clipboard_commands: Default::default(),
        status_commands: Default::default(),
    };
    service.action(Action::ReturnInput).unwrap();
    assert!(service.action(Action::ReturnInput).is_err());
    let mut state = model::tests::fixture(2);
    let own = state.hub.clone();
    service.publish(state.members[&own].node.clone(), None, 1);
    let mut completed = state.members[&own].node.clone();
    completed.name = "Terminal monitor acknowledgement".into();
    service.publish(completed.clone(), None, 2);
    let (latest, _, ready) = service
        .status_commands
        .latest
        .lock()
        .unwrap()
        .take()
        .unwrap();
    assert_eq!(*latest, completed);
    assert_eq!(ready, 2);
    assert!(matches!(receive.try_recv().unwrap(), Command::Action(_)));
    assert!(receive.try_recv().is_err());

    let (commands, mut control) = queue::channel(1);
    commands.try_send(Packet::Ping).ok().unwrap();
    let (clipboard, _clips) = tokio::sync::watch::channel(None);
    let (snapshot, snapshots) = tokio::sync::watch::channel(None);
    let mut sessions = BTreeMap::new();
    sessions.insert(
        "peer".into(),
        Session {
            generation: [1; 32],
            commands,
            clipboard,
            snapshot,
            directory_queued: false,
        },
    );
    broadcast(&sessions, &state);
    state.activation = 2;
    state.members.get_mut(&own).unwrap().input_ready = 2;
    broadcast(&sessions, &state);
    assert!(
        matches!(&**snapshots.borrow().as_ref().unwrap(), Packet::State(latest) if latest.members[&own].input_ready == 2)
    );
    assert!(matches!(control.try_recv().unwrap(), Packet::Ping));
    assert!(control.try_recv().is_err());
}

#[test]
fn migration_preserves_existing_identity_device_choices_and_levels() {
    let root = std::env::temp_dir().join(format!(
        "desk-switch-group-migration-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    let identity = config::create_identity(&root).unwrap();
    let own = config::hex(&identity.public);
    let fixture = model::tests::fixture(2);
    let peer = fixture.members.keys().next().unwrap().clone();
    config::pair(&root, &peer).unwrap();
    std::fs::write(
        root.join("desktop.toml"),
        "[workspace]\nlast_address='[::1]:45878'\npeer_name='Ubuntu'\n",
    )
    .unwrap();
    let identity_bytes = std::fs::read(root.join("identity")).unwrap();
    let peer_bytes = std::fs::read(root.join("peer")).unwrap();
    let mut local = fixture.members.values().next().unwrap().clone();
    local.node.key = own.clone();
    local.node.shared.audio_levels.insert(
        own.clone(),
        workspace::AudioLevel {
            volume: 75,
            muted: false,
        },
    );
    local.node.shared.audio_levels.insert(
        peer.clone(),
        workspace::AudioLevel {
            volume: 25,
            muted: true,
        },
    );
    local.node.shared.devices.insert(
        peer.clone(),
        workspace::devices::Choices {
            speaker: Some("saved output".into()),
            ..Default::default()
        },
    );
    local.node.shared.devices.insert(
        own.clone(),
        workspace::devices::Choices {
            keyboard: Some("saved keyboard".into()),
            ..Default::default()
        },
    );
    let state = load(&root, local.clone()).unwrap();
    assert_eq!(state.members[&own].preferences.audio.volume, 75);
    assert_eq!(state.members[&peer].preferences.audio.volume, 25);
    assert!(state.members[&peer].preferences.audio.muted);
    assert_eq!(
        state.members[&peer].preferences.devices.speaker.as_deref(),
        Some("saved output")
    );
    assert_eq!(
        state.members[&own].preferences.devices.keyboard.as_deref(),
        Some("saved keyboard")
    );
    assert_eq!(
        std::fs::read(root.join("identity")).unwrap(),
        identity_bytes
    );
    assert_eq!(std::fs::read(root.join("peer")).unwrap(), peer_bytes);
    save(&root, &state).unwrap();
    local.node.shared = Default::default();
    let reloaded = load(&root, local).unwrap();
    assert_eq!(reloaded.settings, state.settings);
    assert_eq!(
        reloaded.members[&own].preferences,
        state.members[&own].preferences
    );
    assert_eq!(
        reloaded.members[&peer].preferences,
        state.members[&peer].preferences
    );
    remove_test_root(&root);
}

#[test]
fn mapped_ipv4_members_are_canonical_and_real_ipv6_keeps_its_scope() {
    let mapped: SocketAddr = "[::ffff:127.0.0.1]:45880".parse().unwrap();
    assert_eq!(
        canonical_address(mapped),
        "127.0.0.1:45880".parse().unwrap()
    );
    let scoped = SocketAddr::V6(std::net::SocketAddrV6::new(
        "fe80::1234".parse().unwrap(),
        45880,
        13,
        17,
    ));
    assert_eq!(canonical_address(scoped), scoped);
}

#[test]
fn a_saved_workspace_with_auto_connect_disabled_reconnects_its_pinned_controller_by_ip() {
    let root = std::env::temp_dir().join(format!(
        "desk-switch-manual-controller-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let fixture = model::tests::fixture(3);
    let mut members = Vec::new();
    let mut directories = Vec::new();
    for (index, template) in fixture.members.values().enumerate() {
        let dir = root.join(index.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let identity = config::create_identity(&dir).unwrap();
        let mut member = template.clone();
        member.node.key = config::hex(&identity.public);
        member.node.management = Some(workspace::management::State {
            application: workspace::management::Application {
                theme: "dark".into(),
                language: "en".into(),
                autostart: false,
                auto_connect: false,
                auto_update: false,
                show_remote_cursor: true,
            },
            update: Default::default(),
        });
        member.preferences.audio.volume = if index == 0 { 41 } else { 23 };
        member.address = "127.0.0.1:9".parse().unwrap();
        member.online = false;
        members.push(member);
        directories.push(dir);
    }
    let keys = members
        .iter()
        .map(|member| member.node.key.clone())
        .collect::<Vec<_>>();
    let mut stored = fixture;
    stored.hub = keys[0].clone();
    stored.members = members[..2]
        .iter()
        .map(|member| (member.node.key.clone(), member.clone()))
        .collect();
    stored.settings.clipboard_enabled = true;
    stored.revision = 7;
    let settings = stored.settings.clone();
    for index in 0..2 {
        save(&directories[index], &stored).unwrap();
        config::pair(&directories[index], &keys[1 - index]).unwrap();
    }
    let identity_files = directories[..2]
        .iter()
        .map(|dir| std::fs::read(dir.join("identity")).unwrap())
        .collect::<Vec<_>>();
    let pin_files = directories[..2]
        .iter()
        .map(|dir| std::fs::read(dir.join("peer")).unwrap())
        .collect::<Vec<_>>();
    let mut computers = members
        .into_iter()
        .zip(directories)
        .map(|(member, dir)| Computer {
            service: Service::start(dir.clone(), member.clone(), 0, egui::Context::default())
                .unwrap(),
            state: None,
            dir,
            member,
        })
        .collect::<Vec<_>>();
    let mut forwarded = Vec::new();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers.iter().all(|computer| computer.state.is_some())
    });
    std::thread::sleep(Duration::from_millis(50));
    pump(&mut computers, &mut forwarded);
    assert!(!computers[1].state.as_ref().unwrap().members[&keys[0]].online);
    assert!(!computers[0].state.as_ref().unwrap().members[&keys[1]].online);
    let other = computers[2].state.as_ref().unwrap().members[&keys[2]].address;

    let before = forwarded.len();
    computers[1]
        .service
        .action(Action::Invite {
            address: other,
            key: keys[2].clone(),
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        events[before..].iter().any(|(index, event)| {
            *index == 1 && matches!(event,Event::Error(error) if error.contains("majority"))
        })
    });
    let before = forwarded.len();
    computers[1]
        .service
        .action(Action::Invite {
            address: other,
            key: String::new(),
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        events[before..]
            .iter()
            .any(|(index, event)| *index == 1 && matches!(event, Event::Error(_)))
    });
    assert_eq!(computers[1].state.as_ref().unwrap().hub, keys[0]);
    assert_eq!(computers[1].state.as_ref().unwrap().members.len(), 2);
    assert_eq!(computers[2].state.as_ref().unwrap().members.len(), 1);

    let controller = computers[0].state.as_ref().unwrap().members[&keys[0]].address;
    computers[1]
        .service
        .action(Action::Invite {
            address: controller,
            key: String::new(),
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers[..2].iter().all(|computer| {
            computer.state.as_ref().is_some_and(|state| {
                state.members.len() == 2 && state.members.values().all(|member| member.online)
            })
        })
    });
    for (index, computer) in computers[..2].iter().enumerate() {
        let state = computer.state.as_ref().unwrap();
        assert_eq!(state.workspace_id(), keys[0]);
        assert_eq!(state.settings, settings);
        for key in &keys[..2] {
            assert_eq!(
                state.members[key].preferences,
                stored.members[key].preferences
            );
            assert!(state.members[key].address.is_ipv4());
        }
        assert!(
            !state.members[&keys[index]]
                .node
                .management
                .as_ref()
                .unwrap()
                .application
                .auto_connect
        );
        assert_eq!(
            std::fs::read(computer.dir.join("identity")).unwrap(),
            identity_files[index]
        );
        assert_eq!(
            std::fs::read(computer.dir.join("peer")).unwrap(),
            pin_files[index]
        );
    }
    for computer in &computers {
        computer.service.stop();
    }
    drop(computers);
    std::thread::sleep(Duration::from_millis(100));
    remove_test_root(&root);
}

struct Computer {
    service: Service,
    state: Option<Workspace>,
    dir: PathBuf,
    member: Member,
}
fn pump(computers: &mut [Computer], forwarded: &mut Vec<(usize, Event)>) {
    for (index, computer) in computers.iter_mut().enumerate() {
        for event in computer.service.poll() {
            match event {
                Event::Request(request) => computer.service.approve(request.id, true).unwrap(),
                Event::State(state) => computer.state = Some(*state),
                other => forwarded.push((index, other)),
            }
        }
    }
}
#[track_caller]
fn until(
    computers: &mut [Computer],
    forwarded: &mut Vec<(usize, Event)>,
    condition: impl Fn(&[Computer], &[(usize, Event)]) -> bool,
) {
    let since = Instant::now();
    let caller = std::panic::Location::caller();
    loop {
        pump(computers, forwarded);
        if condition(computers, forwarded) {
            return;
        }
        assert!(
            since.elapsed() < Duration::from_secs(20),
            "Timed out at {caller}: states=(hub,members,online,authority,revision,activation,source,active,intent,intent-health,coordination)={:?}, events={forwarded:?}",
            computers
                .iter()
                .enumerate()
                .map(|(index, computer)| computer.state.as_ref().map(|state| (
                    &state.hub,
                    state.members.len(),
                    state
                        .members
                        .values()
                        .filter(|member| member.online)
                        .count(),
                    &state.authority,
                    state.revision,
                    state.activation,
                    state.plan().input,
                    &state.active_input,
                    &state.input_intent,
                    state.input_intent.as_ref().map(|key| (
                        state.members[key].compatible(),
                        &state.members[key].node.monitor_error,
                    )),
                    failover_coordination(forwarded, index),
                )))
                .collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn four_authenticated_computers_share_settings_manage_each_other_and_reconnect() {
    let root = std::env::temp_dir().join(format!("desk-switch-four-links-{}", std::process::id()));
    let fixture = model::tests::fixture(4);
    let mut computers = Vec::new();
    for (index, member) in fixture.members.values().enumerate() {
        let dir = root.join(index.to_string());
        std::fs::create_dir_all(&dir).unwrap();
        let identity = config::create_identity(&dir).unwrap();
        let mut member = member.clone();
        member.node.key = config::hex(&identity.public);
        let service =
            Service::start(dir.clone(), member.clone(), 0, egui::Context::default()).unwrap();
        computers.push(Computer {
            service,
            state: None,
            dir,
            member,
        });
    }
    let keys = computers
        .iter()
        .map(|computer| computer.member.node.key.clone())
        .collect::<Vec<_>>();
    let ready = |computers: &[Computer], events: &[(usize, Event)], count: usize| {
        let Some(first) = computers[0].state.as_ref() else {
            return false;
        };
        let Some(leader) = keys[..count].iter().position(|key| key == &first.hub) else {
            return false;
        };
        failover_coordination(events, leader)
            .is_some_and(|(hub, writable, _, _)| writable && hub.as_ref() == Some(&first.hub))
            && computers[..count].iter().all(|computer| {
                computer.state.as_ref().is_some_and(|state| {
                    let mut reconciled = state.clone();
                    reconciled.reconcile_input();
                    state.authority.is_some()
                        && state.authority == first.authority
                        && state.revision == first.revision
                        && state.activation == first.activation
                        && state.workspace_id() == keys[0]
                        && state.hub == first.hub
                        && state.members.len() == count
                        && state.members.values().all(|member| member.online)
                        && state.active_input == reconciled.active_input
                        && state.input_intent == reconciled.input_intent
                        && state.activation == reconciled.activation
                })
            })
    };
    let mut forwarded = Vec::new();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers.iter().all(|computer| computer.state.is_some())
    });
    for index in 1..4 {
        let address = computers[index].state.as_ref().unwrap().members[&keys[index]].address;
        // Once two members are established, initiate the next invite
        // from a follower and confirm its forwarded pairing code there.
        let inviter = usize::from(index == 2);
        until(&mut computers, &mut forwarded, |_, events| {
            failover_coordination(events, inviter)
                .is_some_and(|(leader, writable, _, _)| leader.is_some() && writable)
        });
        computers[inviter]
            .service
            .action(Action::Invite {
                address,
                key: keys[index].clone(),
            })
            .unwrap();
        until(&mut computers, &mut forwarded, |computers, events| {
            ready(computers, events, index + 1)
        });
    }
    until(&mut computers, &mut forwarded, |computers, events| {
        ready(computers, events, 4)
    });
    let revision = computers[3].state.as_ref().unwrap().revision;
    let mut settings = computers[3].state.as_ref().unwrap().settings.clone();
    settings.clipboard_enabled = true;
    computers[3]
        .service
        .action(Action::Settings {
            expected: revision,
            value: settings,
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers
            .iter()
            .all(|computer| computer.state.as_ref().unwrap().settings.clipboard_enabled)
    });
    let before = computers[1].state.as_ref().unwrap().members[&keys[2]]
        .preferences
        .clone();
    let mut after = before.clone();
    after.audio.volume = 23;
    computers[1]
        .service
        .action(Action::Member {
            key: keys[2].clone(),
            expected: before,
            value: after,
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers.iter().all(|computer| {
            computer.state.as_ref().unwrap().members[&keys[2]]
                .preferences
                .audio
                .volume
                == 23
        })
    });
    computers[3]
        .service
        .action(Action::Manage {
            target: keys[2].clone(),
            message: workspace::management::Message::CheckUpdates { id: 42 },
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        events.iter().any(|(index,event)|*index==2 && matches!(event,Event::Management { source, message: workspace::management::Message::CheckUpdates { id:42 } } if source==&keys[3]))
    });
    computers[2]
        .service
        .action(Action::Manage {
            target: keys[3].clone(),
            message: workspace::management::Message::Reply {
                id: 42,
                error: None,
            },
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        events.iter().any(|(index,event)|*index==3 && matches!(event,Event::Management { source, message: workspace::management::Message::Reply { id:42, error:None } } if source==&keys[2]))
    });

    // A malformed authenticated peer report must fail only that message;
    // the controller and every other link remain usable afterwards.
    let mut invalid = computers[1].member.node.clone();
    invalid.hardware.audio_score = 101;
    computers[1]
        .service
        .commands
        .try_send(Command::Raw(
            keys[0].clone(),
            Box::new(Packet::Node(Box::new(invalid), None, 0)),
        ))
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        events.iter().any(|(index,event)|*index==1 && matches!(event,Event::Error(error) if error.contains("invalid audio information")))
    });

    for (sender, target, id) in [(3, 2, 43), (0, 2, 44), (2, 0, 45)] {
        let message = workspace::update::Message::Handoff(id);
        computers[sender]
            .service
            .action(Action::Update {
                target: keys[target].clone(),
                message: message.clone(),
            })
            .unwrap();
        until(&mut computers, &mut forwarded, |_, events| {
            events.iter().any(|(index,event)|*index==target && matches!(event,Event::Update {source,message:received} if source==&keys[sender] && received==&message))
        });
        until(&mut computers, &mut forwarded, |_, events| {
            events.iter().any(|(index, event)| {
                *index == sender
                    && matches!(event,Event::UpdateSent{target: peer, message: received} if peer==&keys[target] && received==&message)
            })
        });
        assert!(!forwarded.iter().any(|(index, event)| *index != sender
            && matches!(event,Event::UpdateSent{target: peer, message: received} if peer==&keys[target] && received==&message)));
    }
    use sha2::{Digest, Sha256};
    let bytes = b"Shared clipboard across four authenticated PCs".to_vec();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    computers[3]
        .service
        .action(Action::Clipboard {
            mime: "text/plain".into(),
            bytes: bytes.clone(),
            digest: digest.clone(),
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |_, events| {
        (0..3).all(|receiver|events.iter().any(|(index,event)|*index==receiver && matches!(event,Event::Clipboard {source,bytes:received,digest:checksum,..} if source==&keys[3] && received==&bytes && checksum==&digest)))
    });
    assert!(
        !forwarded.iter().any(|(index, event)| *index == 3
            && matches!(event,Event::Clipboard {digest:checksum,..} if checksum==&digest)),
        "Do not echo the source's own clipboard back to it"
    );
    computers[1]
        .service
        .action(Action::Activate {
            key: keys[3].clone(),
        })
        .unwrap();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers.iter().all(|computer| {
            computer.state.as_ref().unwrap().active_input.as_ref() == Some(&keys[3])
        })
    });
    let restart_events = forwarded.len();
    computers[3].service.stop();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers[0]
            .state
            .as_ref()
            .is_some_and(|state| !state.members[&keys[3]].online)
    });
    std::thread::sleep(Duration::from_millis(50));
    computers[3].service = Service::start(
        computers[3].dir.clone(),
        computers[3].member.clone(),
        0,
        egui::Context::default(),
    )
    .unwrap();
    until(&mut computers, &mut forwarded, |computers, _| {
        computers.iter().all(|computer| {
            computer.state.as_ref().is_some_and(|state| {
                state.members.len() == 4 && state.members.values().all(|member| member.online)
            })
        })
    });
    assert!(computers.iter().all(|computer| {
        computer.state.as_ref().unwrap().members[&keys[2]]
            .preferences
            .audio
            .volume
            == 23
    }));
    assert!(
        forwarded[restart_events..]
            .iter()
            .any(|(index, event)| *index == 0
                && matches!(event,Event::Reconnecting {key,..} if key==&keys[3])),
        "A known peer's stop must be reported as reconnecting"
    );
    assert!(
        !forwarded[restart_events..]
            .iter()
            .any(|(_, event)| matches!(event, Event::Error(_))),
        "Ordinary stop/restart recovery produced a hard error: {:?}",
        &forwarded[restart_events..]
    );
    for computer in &computers {
        computer.service.stop();
    }
    drop(computers);
    std::thread::sleep(Duration::from_millis(100));
    remove_test_root(&root);
}
