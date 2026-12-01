//! Drives the workspace event loop and binds it to timers and TCP accept.

use super::{
    Control,
    durability::{DURABLE, LOCATIONS, LocalStateFailure, admission},
    validation::restore_workspace,
};
use crate::{
    config,
    group::{
        consensus::{Engine, HardState},
        model::Workspace,
        net::{
            Action, Event,
            connection::{Incoming, Internal, setup},
            framing::AUTH,
            links::{Links, close_session, send},
            protocol::{Intent, Packet},
            service::{ClipboardCommand, Command, Notify, StatusCommand},
            storage::save,
        },
    },
    workspace,
};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, VecDeque},
    net::SocketAddr,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{
    net::TcpListener,
    sync::{mpsc as queue, oneshot},
    time::timeout,
};

struct PendingApproval {
    owner: Option<String>,
    reply: oneshot::Sender<bool>,
}

pub(in crate::group::net) async fn run(
    listener: std::net::TcpListener,
    dir: PathBuf,
    state: Workspace,
    mut commands: queue::Receiver<Command>,
    status_commands: Arc<StatusCommand>,
    clipboard_commands: Arc<ClipboardCommand>,
    notify: Notify,
) -> Result<()> {
    let listener = TcpListener::from_std(listener)?;
    let identity = config::load_identity(&dir)?;
    let own = config::hex(&identity.public);
    let admission = admission(&dir, &own)?;
    let local = state.members[&own].clone();
    let (sender, mut incoming) = queue::channel(256);
    let internal = Internal {
        sender,
        dialing: Default::default(),
    };
    let mut locations = match std::fs::read(dir.join(LOCATIONS)) {
        Ok(data) => serde_json::from_slice::<BTreeMap<String, SocketAddr>>(&data)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => BTreeMap::new(),
        Err(error) => return Err(error.into()),
    };
    locations.insert(own.clone(), local.address);
    let engine = match std::fs::read(dir.join(DURABLE)) {
        Ok(data) => {
            let hard: HardState = serde_json::from_slice(&data)?;
            ensure!(
                admission.as_ref().is_none_or(|id| id == &hard.workspace_id),
                "Workspace admission and voting records disagree; automatic recovery stopped"
            );
            Some(Engine::new(own.clone(), hard, 0)?)
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && (state.authority.is_some() || admission.is_some()) =>
        {
            bail!(
                "The workspace voting record is missing. Automatic recovery with this identity is unsafe; rejoin the workspace with a new identity."
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && state.hub == own => {
            let voters = state.members.keys().cloned().collect();
            let mut genesis = state.clone();
            if genesis.input_intent.is_none() {
                genesis.input_intent = genesis.active_input.clone();
            }
            Some(Engine::new(
                own.clone(),
                HardState::bootstrap(
                    state.workspace_id().to_owned(),
                    voters,
                    serde_json::to_vec(&genesis)?,
                )?,
                0,
            )?)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
    };
    let canonical = engine
        .as_ref()
        .map(restore_workspace)
        .transpose()?
        .unwrap_or_else(|| state.clone());
    let mut control = Control {
        own: own.clone(),
        dir,
        identity,
        local: local.clone(),
        canonical,
        visible: state,
        observed: [(own.clone(), local)].into(),
        locations,
        engine,
        saved: None,
        admission,
        links: Links::default(),
        internal,
        notify,
        receipts: Default::default(),
        actions: VecDeque::new(),
        additions: VecDeque::new(),
        joining: None,
        last_coordination: None,
        clock: Instant::now(),
        connected_once: false,
        state_dirty: true,
        auto_dirty: true,
        directory_snapshot: Default::default(),
        last_reconnect: BTreeMap::new(),
        #[cfg(test)]
        fail_commit_persist: false,
    };
    control.persist()?;
    if control.engine.as_ref().is_some_and(Engine::removed) {
        control.notify.event(Event::Removed);
        return Ok(());
    }
    if let Some(engine) = &mut control.engine {
        let result = engine.tick(0);
        control.effects(result)?;
    }
    control.refresh()?;
    control.notify.state(&control.visible);
    control.coordination();
    let permits = Arc::new(tokio::sync::Semaphore::new(8));
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut reconnect = tokio::time::interval(Duration::from_secs(3));
    reconnect.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut approvals = BTreeMap::<[u8; 32], PendingApproval>::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if let Ok(permit) = permits.clone().try_acquire_owned() {
                    let local = control.observation();
                    let state = control.handshake();
                    let internal = control.internal.clone();
                    let identity = config::Identity { private: control.identity.private, public: control.identity.public };
                    tokio::spawn(async move {
                        let _permit = permit;
                        let mut peer = String::new();
                        let result = async {
                            let candidate = timeout(AUTH, workspace::net::authenticate(stream, &identity, &local.node.name, false, None, local.address.port())).await??;
                            let key = config::hex(&candidate.key);
                            if state.members.contains_key(&key) { peer = key; }
                            setup(candidate, local, state, Intent::Invite, internal.clone(), None, None).await
                        }.await;
                        if let Err(error) = result { let _ = internal.send(Incoming::Closed(peer, None, Some(error))).await; }
                    });
                }
            }
            command = commands.recv() => match command {
                Some(Command::Disconnect) | None => break,
                #[cfg(test)]
                Some(Command::Raw(target, packet)) => { let _ = send(&control.links, &target, *packet); }
                #[cfg(test)]
                Some(Command::FailCommitPersistence(armed)) => { control.fail_commit_persist = true; let _ = armed.send(()); }
                Some(Command::Action(action)) => {
                    if let Action::ApproveInvite { id, accept } = *action {
                        if approvals.get(&id).is_some_and(|pending| pending.owner.is_none()) {
                            if let Some(pending) = approvals.remove(&id) {
                                let _ = pending.reply.send(accept);
                            }
                        } else if let Some(leader) = control.engine.as_ref().and_then(Engine::leader) {
                            let _ = send(&control.links, leader, Packet::Action(Action::ApproveInvite { id, accept }));
                        }
                        continue;
                    }
                    if let Err(error) = control.action(&own, *action) {
                        if error.downcast_ref::<LocalStateFailure>().is_some() { return Err(error); }
                        control.user_error(&own, error);
                    }
                }
            },
            _ = status_commands.changed.notified() => {
                let latest = status_commands.latest.lock().unwrap().take();
                if let Some((node, native, _ready)) = latest {
                    control.local.node = *node;
                    if native.is_some() { control.local.native_output = native; }
                    control.local.input_ready = 0;
                    control.observed.insert(own.clone(), control.local.clone());
                    control.state_dirty = true;
                    control.auto_dirty = true;
                    control.announce();
                }
            }
            _ = clipboard_commands.changed.notified() => {
                let latest = clipboard_commands.latest.lock().unwrap().take();
                if let Some(action) = latest && let Err(error) = control.action(&own, action) { control.user_error(&own, error); }
            }
            _ = tick.tick() => {
                let now = control.now();
                if let Some(engine) = &mut control.engine { let result = engine.tick(now); control.effects(result)?; }
            }
            _ = reconnect.tick() => { control.dial_saved(); }
            event = incoming.recv() => match event.context("Workspace event loop stopped")? {
                Incoming::Consent { owner, request, accept } => {
                    if approvals.len() < 16 {
                        let id = request.id;
                        if let Some(key) = &owner {
                            if !control.canonical.members.contains_key(key)
                                || send(&control.links, key, Packet::PairingPrompt(request)).is_err()
                            {
                                continue;
                            }
                        } else {
                            control.notify.event(Event::Request(request));
                        }
                        approvals.insert(id, PendingApproval { owner, reply: accept });
                    }
                }
                Incoming::Ready { candidate, member, controller, mesh, workspace_id, dial: _dial } => {
                    if let Err(error) = control.ready(candidate, *member, controller, mesh, workspace_id) {
                        if error.downcast_ref::<LocalStateFailure>().is_some() { return Err(error); }
                        control.user_error(&own, error);
                    }
                }
                Incoming::Packet(key, generation, packet) => {
                    if !control.links.packet(&key, generation) {
                        continue;
                    }
                    if let Packet::Action(Action::ApproveInvite { id, accept }) = packet {
                        if control.canonical.members.contains_key(&key)
                            && approvals.get(&id).is_some_and(|pending| pending.owner.as_ref() == Some(&key))
                            && let Some(pending) = approvals.remove(&id)
                        {
                            let _ = pending.reply.send(accept);
                        }
                        continue;
                    }
                    if let Err(error) = control.packet(&key, packet) {
                        if error.downcast_ref::<LocalStateFailure>().is_some() { return Err(error); }
                        control.user_error(&key, error);
                    }
                }
                Incoming::Closed(key, generation, error) => {
                    if let Some(generation) = generation && !close_session(&mut control.links, &mut control.visible, &mut control.receipts, &own, &key, generation) { continue; }
                    if generation.is_some() {
                        control.state_dirty = true;
                        control.auto_dirty = true;
                    }
                    if let Some(error) = error && !control.links.contains_key(&key) {
                        control.connection_error(key, error, false);
                    }
                }
                Incoming::DialFailed(key, error) => {
                    if !control.links.contains_key(&key) { control.connection_error(key, error, true); }
                }
            }
        }
        approvals.retain(|id, pending| {
            if !pending.reply.is_closed() {
                return true;
            }
            if let Some(key) = &pending.owner {
                let _ = send(&control.links, key, Packet::PairingExpired(*id));
            } else {
                control.notify.event(Event::RequestExpired(*id));
            }
            false
        });
        if control.engine.as_ref().is_some_and(Engine::removed) {
            control.notify.event(Event::Removed);
            break;
        }
        control.drive()?;
        control.directory();
    }
    control.links.shutdown();
    control.persist()?;
    if control.canonical.members.contains_key(&own) {
        save(&control.dir, &control.canonical)?;
    }
    Ok(())
}
