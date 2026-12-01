//! Tracks active and retiring sessions during authenticated link handover.

use super::{
    actions::UpdateReceipts,
    connection::{Incoming, Internal},
    framing::{AUTH, read_packet, write_timed},
    protocol::Packet,
};
use crate::{config, group::model::Workspace, workspace::net::Candidate};
use anyhow::{Context, Result, ensure};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{sync::mpsc as queue, time::timeout};

pub(super) fn start_session(candidate: Candidate, internal: Internal) -> Session {
    let generation = candidate.connection;
    let (send, mut outgoing) = queue::channel(128);
    let (clipboard, mut clips) = tokio::sync::watch::channel::<Option<Arc<Packet>>>(None);
    let (snapshot, mut snapshots) = tokio::sync::watch::channel::<Option<Arc<Packet>>>(None);
    tokio::spawn(async move {
        let key = config::hex(&candidate.key);
        let noise = Arc::new(Mutex::new(candidate.noise));
        let (mut read, mut write) = candidate.stream.into_split();
        let reader_noise = noise.clone();
        let reader_internal = internal.clone();
        let reader_key = key.clone();
        let mut reader = tokio::spawn(async move {
            loop {
                let packet = timeout(
                    Duration::from_secs(45),
                    read_packet(&mut read, &reader_noise),
                )
                .await??;
                reader_internal
                    .send(Incoming::Packet(reader_key.clone(), generation, packet))
                    .await?;
            }
            #[allow(unreachable_code)]
            Ok::<(), anyhow::Error>(())
        });
        let result = loop {
            tokio::select! {
                result = &mut reader => break result.map_err(anyhow::Error::from).and_then(|result|result),
                packet = outgoing.recv() => {
                    let Some(packet) = packet else { break Ok(()); };
                    if let Err(error) = write_timed(&mut write, &noise, &packet, Duration::from_secs(30)).await { break Err(error); }
                }
                changed=clips.changed()=>{
                    if changed.is_err(){break Ok(());}
                    let latest=clips.borrow_and_update().clone();
                    if let Some(latest)=latest && let Err(error)=write_timed(&mut write,&noise,&latest,Duration::from_secs(30)).await{break Err(error);}
                }
                changed=snapshots.changed()=>{
                    if changed.is_err(){break Ok(());}
                    let latest=snapshots.borrow_and_update().clone();
                    if let Some(latest)=latest && let Err(error)=write_timed(&mut write,&noise,&latest,Duration::from_secs(30)).await{break Err(error);}
                }
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    if let Err(error) = write_timed(&mut write, &noise, &Packet::Ping, AUTH).await { break Err(error); }
                }
            }
        };
        reader.abort();
        let _ = internal
            .send(Incoming::Closed(key, Some(generation), result.err()))
            .await;
    });
    Session {
        generation,
        commands: send,
        clipboard,
        snapshot,
        directory_queued: false,
    }
}

pub(super) struct Session {
    pub(super) generation: [u8; 32],
    pub(super) commands: queue::Sender<Packet>,
    pub(super) clipboard: tokio::sync::watch::Sender<Option<Arc<Packet>>>,
    pub(super) snapshot: tokio::sync::watch::Sender<Option<Arc<Packet>>>,
    pub(super) directory_queued: bool,
}
pub(super) type Sessions = BTreeMap<String, Session>;

pub(super) const MAX_RETIRED_PER_PEER: usize = 4;
#[derive(Default)]
pub(super) struct Links {
    pub(super) active: Sessions,
    pub(super) retired: BTreeMap<String, Vec<Session>>,
}
impl std::ops::Deref for Links {
    type Target = Sessions;
    fn deref(&self) -> &Self::Target {
        &self.active
    }
}
impl Links {
    pub(super) fn accepts(&self, key: &str, generation: [u8; 32]) -> Result<bool> {
        if self
            .active
            .get(key)
            .is_some_and(|session| session.generation <= generation)
        {
            return Ok(false);
        }
        ensure!(
            self.retired
                .get(key)
                .is_none_or(|sessions| sessions.len() < MAX_RETIRED_PER_PEER),
            "Too many unconfirmed workspace handovers for one computer"
        );
        Ok(true)
    }
    pub(super) fn install(&mut self, key: String, session: Session) -> Result<bool> {
        if !self.accepts(&key, session.generation)? {
            return Ok(false);
        }
        if let Some(previous) = self.active.insert(key.clone(), session) {
            // Retain all senders until a packet on the replacement proves the
            // peer has activated it. Closing the old socket earlier can offline
            // the peer before it processes its replacement Ready event.
            self.retired.entry(key).or_default().push(previous);
        }
        Ok(true)
    }
    pub(super) fn packet(&mut self, key: &str, generation: [u8; 32]) -> bool {
        if !self
            .active
            .get(key)
            .is_some_and(|session| session.generation == generation)
        {
            return false;
        }
        self.retired.remove(key);
        true
    }
    pub(super) fn closed(&mut self, key: &str, generation: [u8; 32]) -> bool {
        if self
            .active
            .get(key)
            .is_some_and(|session| session.generation == generation)
        {
            self.active.remove(key);
            self.retired.remove(key);
            return true;
        }
        if let Some(retired) = self.retired.get_mut(key) {
            retired.retain(|session| session.generation != generation);
            if retired.is_empty() {
                self.retired.remove(key);
            }
        }
        false
    }
    pub(super) fn shutdown(&mut self) {
        self.active.clear();
        self.retired.clear();
    }
}

pub(super) fn close_session(
    links: &mut Links,
    state: &mut Workspace,
    receipts: &mut UpdateReceipts,
    _own: &str,
    key: &str,
    generation: [u8; 32],
) -> bool {
    if !links.closed(key, generation) {
        return false;
    }
    receipts.closed(key, &state.hub);
    if let Some(member) = state.members.get_mut(key) {
        member.online = false;
    }
    true
}
pub(super) fn send(sessions: &Sessions, key: &str, packet: Packet) -> Result<()> {
    sessions
        .get(key)
        .context("The computer is offline")?
        .commands
        .try_send(packet)
        .context("The computer's command queue is busy")?;
    Ok(())
}
#[cfg(test)]
pub(super) fn broadcast(sessions: &Sessions, state: &Workspace) {
    let snapshot = Arc::new(Packet::State(Box::new(state.clone())));
    for session in sessions.values() {
        session.snapshot.send_replace(Some(snapshot.clone()));
    }
}
