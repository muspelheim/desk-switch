//! Admits authenticated peers and establishes the accepted workspace authority.

use super::{Control, validation::validate_image};
use crate::{
    group::{
        consensus::{Engine, HardState},
        model::{Authority, Member, Workspace},
        net::{
            connection::canonical_address,
            links::{send, start_session},
            protocol::Packet,
            storage::hello_observation,
        },
    },
    workspace::net::Candidate,
};
use anyhow::{Result, ensure};

impl Control {
    pub(super) fn handshake(&self) -> Workspace {
        let mut state = self.canonical.clone();
        if let Some(engine) = &self.engine {
            state.authority = Some(Authority {
                workspace_id: engine.hard_state().workspace_id.clone(),
                term: engine.hard_state().term.max(1),
                index: engine.hard_state().commit_index.max(1),
            });
        }
        state
            .members
            .entry(self.own.clone())
            .or_insert_with(|| self.local.clone());
        if let Some(engine) = &self.engine {
            let trusted = engine.members();
            for entry in engine.hard_state().entries.iter().rev() {
                if trusted.iter().all(|key| state.members.contains_key(key)) {
                    break;
                }
                if let Ok(pending) = serde_json::from_slice::<Workspace>(&entry.data) {
                    for (key, member) in pending.members {
                        if trusted.contains(&key) {
                            state.members.entry(key).or_insert(member);
                        }
                    }
                }
            }
            for key in trusted {
                if let Some(member) = self.observed.get(&key) {
                    state.members.entry(key).or_insert_with(|| member.clone());
                }
            }
        }
        for member in &self.additions {
            state
                .members
                .entry(member.node.key.clone())
                .or_insert_with(|| member.clone());
        }
        if let Some(leader) = self.engine.as_ref().and_then(Engine::leader) {
            state.hub = leader.to_owned();
        }
        state
    }

    pub(super) fn bootstrap(&mut self, key: &str, image: HardState) -> Result<()> {
        let mut canonical = validate_image(&image)?;
        let cross_workspace = image.workspace_id != self.workspace_id();
        let invited = self
            .joining
            .as_ref()
            .is_some_and(|(peer, id)| peer == key && id == &image.workspace_id);
        ensure!(
            !cross_workspace || invited,
            "A different workspace cannot replace this membership without an invitation"
        );
        if !invited {
            ensure!(self.trusted().contains(key), "Unknown bootstrap sender");
            ensure!(
                image.workspace_id == self.workspace_id(),
                "Workspace bootstrap identity changed"
            );
            if image.commit_index == 0 && key != self.canonical.workspace_id() {
                // Saved peers may race the first original-hub initialization.
                // Their uncommitted directory grants no authority or new keys.
                return Ok(());
            }
        }
        if let Some(engine) = &mut self.engine
            && !cross_workspace
        {
            if !engine.hard_state().configuration.members().contains(key) {
                // A locally pending learner cannot prove a committed prefix.
                // If it has since been admitted elsewhere, ordinary Append
                // advances this follower through the locally trusted log.
                return Ok(());
            }
            if image.commit_index < engine.committed().0 {
                return Ok(());
            }
            let result = engine.catch_up(key, image, self.clock.elapsed().as_millis() as u64);
            return self.effects(result);
        }
        ensure!(
            !(cross_workspace || invited) || !self.canonical.switch_pending(),
            "Wait for the pending monitor command before joining another workspace"
        );
        if image.commit_index > 0 {
            canonical.authority = Some(Authority {
                workspace_id: image.workspace_id.clone(),
                term: image.snapshot_term,
                index: image.commit_index,
            });
        }
        canonical.validate()?;
        self.canonical = canonical;
        self.state_dirty = true;
        self.auto_dirty = true;
        self.engine = Some(Engine::new(self.own.clone(), image, self.now())?);
        self.saved = None;
        self.persist()?;
        Ok(())
    }

    pub(super) fn ready(
        &mut self,
        candidate: Candidate,
        mut member: Member,
        controller: bool,
        mesh: bool,
        workspace_id: String,
    ) -> Result<()> {
        let key = member.node.key.clone();
        if !self.links.accepts(&key, candidate.connection)? {
            return Ok(());
        }
        let mut local_address = canonical_address(candidate.stream.local_addr()?);
        local_address.set_port(self.local.address.port());
        self.local.address = local_address;
        self.locations.insert(self.own.clone(), local_address);
        let address = canonical_address(candidate.address);
        self.locations.insert(key.clone(), address);
        member.address = address;
        member = hello_observation(&self.canonical, member);
        if mesh {
            ensure!(
                workspace_id == self.workspace_id() && self.trusted().contains(&key),
                "The computer is not a saved member of this workspace"
            );
        } else if controller {
            ensure!(
                self.leader_ready(),
                "Reconnect a majority of saved computers before adding another computer"
            );
            ensure!(
                !self.canonical.members.contains_key(&key),
                "This computer is already a member of the workspace"
            );
            ensure!(
                self.additions.len() < 16,
                "Too many pending workspace invitations"
            );
        } else {
            ensure!(
                self.canonical.members.len() <= 1,
                "Leave the existing workspace before joining another"
            );
            ensure!(
                !self.canonical.switch_pending(),
                "Wait for the pending monitor command before joining another workspace"
            );
            self.joining = Some((key.clone(), workspace_id));
        }
        let link = start_session(candidate, self.internal.clone());
        ensure!(
            self.links.install(key.clone(), link)?,
            "Workspace handover was superseded"
        );
        self.connected_once = true;
        self.last_reconnect.remove(&key);
        self.state_dirty = true;
        self.auto_dirty = true;
        self.observed.insert(key.clone(), member.clone());
        let _ = send(
            &self.links,
            &key,
            Packet::Observation(Box::new(self.observation())),
        );
        if (mesh || controller)
            && let Some(engine) = &self.engine
            && (engine.committed().0 > 0 || self.own == self.workspace_id())
            && engine
                .hard_state()
                .configuration
                .members()
                .contains(&self.own)
        {
            let _ = send(
                &self.links,
                &key,
                Packet::Bootstrap(Box::new(engine.export())),
            );
            if let Some(seed) = engine.export_pending_joint()
                && matches!(
                    &seed.message,
                    crate::group::consensus::Message::StageJoint { recipient, .. }
                        if recipient == &key
                )
            {
                // A committed prefix precedes its single consented joint
                // entry on the same authenticated stream. Neither packet
                // grants application membership before the quorum commits.
                let _ = send(&self.links, &key, Packet::Consensus(seed));
            }
        }
        if !mesh && controller {
            self.additions.push_back(member);
        }
        self.save_locations()?;
        self.directory();
        Ok(())
    }
}
