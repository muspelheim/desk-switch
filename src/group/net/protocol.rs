//! Defines workspace messages and validates clipboard payloads.

use crate::{
    group::{
        self,
        model::{Member, MemberPreferences, Settings, Workspace},
    },
    workspace::{self, Node},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, net::SocketAddr};

mod clipboard_bytes {
    use base64::Engine;
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(bytes: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(bytes))
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<u8>, D::Error> {
        let value = String::deserialize(deserializer)?;
        if value.len() > 12 * 1024 * 1024 {
            return Err(serde::de::Error::custom("Clipboard data is too large"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(value)
            .map_err(serde::de::Error::custom)?;
        if bytes.len() > 8 * 1024 * 1024 {
            return Err(serde::de::Error::custom("Clipboard data is too large"));
        }
        Ok(bytes)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub enum Action {
    SetLayout {
        expected: u64,
        layout: group::layout::Layout,
    },
    ActivateDisplay {
        target: group::layout::DisplayTarget,
        entry: Option<crate::edge::Entry>,
    },
    CrossEdge {
        crossing: crate::edge::Crossing,
    },
    Settings {
        expected: u64,
        value: Settings,
    },
    Member {
        key: String,
        expected: MemberPreferences,
        value: MemberPreferences,
    },
    Activate {
        key: String,
    },
    ActivateEdge {
        key: String,
        position: u16,
    },
    ReturnInput,
    EdgePause(bool),
    RemoveMember {
        key: String,
    },
    PhoneRemote {
        workspace: String,
        key: String,
        name: Option<String>,
        #[serde(default)]
        reapprove: bool,
    },
    MonitorResult {
        id: u64,
        error: Option<String>,
    },
    MonitorPrepared {
        id: u64,
        error: Option<String>,
    },
    Invite {
        address: SocketAddr,
        key: String,
    },
    ApproveInvite {
        id: [u8; 32],
        accept: bool,
    },
    Manage {
        target: String,
        message: workspace::management::Message,
    },
    Update {
        target: String,
        message: workspace::update::Message,
    },
    Clipboard {
        mime: String,
        #[serde(with = "clipboard_bytes")]
        bytes: Vec<u8>,
        digest: String,
    },
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Request {
    pub id: [u8; 32],
    pub name: String,
    pub code: String,
}

#[derive(Debug)]
pub enum Event {
    Request(Request),
    RequestExpired([u8; 32]),
    Removed,
    State(Box<Workspace>),
    Management {
        source: String,
        message: workspace::management::Message,
    },
    Update {
        source: String,
        message: workspace::update::Message,
    },
    UpdateSent {
        target: String,
        message: workspace::update::Message,
    },
    Clipboard {
        source: String,
        mime: String,
        bytes: Vec<u8>,
        digest: String,
    },
    Reconnecting {
        key: String,
        reason: String,
    },
    IncompatibleWorkspace {
        key: String,
        address: SocketAddr,
        version: String,
    },
    Coordination {
        leader: Option<String>,
        writable: bool,
        online: usize,
        quorum: usize,
    },
    Error(String),
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(super) enum Intent {
    Invite,
    Join,
    Mesh,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Packet {
    Hello {
        protocol: u16,
        intent: Intent,
        workspace: Option<String>,
    },
    Introduction {
        member: Box<Member>,
        hub: String,
        count: usize,
        workspace_id: String,
    },
    Decision(bool),
    PairingPrompt(Request),
    PairingExpired([u8; 32]),
    Bootstrap(Box<group::consensus::HardState>),
    Consensus(group::consensus::Rpc),
    Observation(Box<Member>),
    Directory(BTreeMap<String, SocketAddr>),
    State(Box<Workspace>),
    Node(Box<Node>, Option<workspace::AudioLevel>, u64),
    Action(Action),
    Management {
        source: String,
        target: String,
        message: workspace::management::Message,
    },
    Update {
        source: String,
        target: String,
        message: workspace::update::Message,
    },
    UpdateAck {
        source: String,
        target: String,
        message: workspace::update::Message,
    },
    Clipboard {
        source: String,
        mime: String,
        #[serde(with = "clipboard_bytes")]
        bytes: Vec<u8>,
        digest: String,
    },
    Ping,
    Error(String),
}

#[cfg(feature = "android-remote")]
pub(crate) fn remote_text(value: serde_json::Value, peer: &str) -> Result<String> {
    use sha2::Digest;
    let Packet::Clipboard {
        source,
        mime,
        bytes,
        digest,
    } = serde_json::from_value(value)?
    else {
        anyhow::bail!("Only a text clipboard record is accepted from a phone remote");
    };
    ensure!(
        source == peer,
        "Remote text identity does not match its authenticated connection"
    );
    ensure!(
        mime == "text/plain;charset=utf-8" && !bytes.is_empty() && bytes.len() <= 8192,
        "Remote text must be UTF-8 and at most 8 KiB"
    );
    ensure!(
        crate::config::hex(&sha2::Sha256::digest(&bytes)) == digest,
        "Remote text checksum mismatch"
    );
    Ok(String::from_utf8(bytes)?)
}

#[cfg(feature = "android-remote")]
pub(crate) fn remote_text_ack() -> serde_json::Value {
    serde_json::to_value(Packet::Ping).unwrap()
}

pub(super) fn clipboard_data(mime: &str, bytes: &[u8], digest: &str) -> Result<()> {
    ensure!(
        ["text/plain", "image/png"].contains(&mime) && bytes.len() <= 8 * 1024 * 1024,
        "Unsupported clipboard data"
    );
    use sha2::{Digest, Sha256};
    ensure!(
        digest.len() == 64 && format!("{:x}", Sha256::digest(bytes)) == digest,
        "Clipboard checksum mismatch"
    );
    Ok(())
}
