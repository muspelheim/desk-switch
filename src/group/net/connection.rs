//! Establishes authenticated links and preserves peer identity across retries.

use super::{
    CONSENT_TIMEOUT, Event, Request,
    framing::{AUTH, read_packet, write_packet, write_timed},
    protocol::{Intent, Packet},
};
use crate::{
    config,
    group::model::{self, Member, Workspace},
    workspace::{self, net::Candidate},
};
use anyhow::{Result, bail, ensure};
use std::{
    collections::BTreeSet,
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tokio::{
    net::TcpStream,
    sync::{mpsc as queue, oneshot},
    time::timeout,
};

pub(super) fn canonical_address(address: SocketAddr) -> SocketAddr {
    if let SocketAddr::V6(value) = address
        && let Some(ip) = value.ip().to_ipv4_mapped()
    {
        SocketAddr::new(ip.into(), value.port())
    } else {
        // A genuine IPv6 endpoint keeps its flow information and interface scope.
        address
    }
}

pub(super) enum Incoming {
    Consent {
        owner: Option<String>,
        request: Request,
        accept: oneshot::Sender<bool>,
    },
    Ready {
        candidate: Candidate,
        member: Box<Member>,
        controller: bool,
        mesh: bool,
        workspace_id: String,
        dial: Option<DialPermit>,
    },
    Packet(String, [u8; 32], Packet),
    DialFailed(String, anyhow::Error),
    Closed(String, Option<[u8; 32]>, Option<anyhow::Error>),
}

#[derive(Clone)]
pub(super) struct Internal {
    pub(super) sender: queue::Sender<Incoming>,
    pub(super) dialing: Arc<Mutex<BTreeSet<String>>>,
}
impl Internal {
    pub(super) async fn send(&self, event: Incoming) -> Result<()> {
        self.sender
            .send(event)
            .await
            .map_err(|_| anyhow::anyhow!("Workspace event loop stopped"))
    }
    pub(super) fn reserve_dial(&self, peer: &str, address: SocketAddr) -> Option<DialPermit> {
        let key = if peer.is_empty() {
            format!("address:{}", canonical_address(address))
        } else {
            format!("peer:{peer}")
        };
        self.dialing
            .lock()
            .unwrap()
            .insert(key.clone())
            .then(|| DialPermit {
                key,
                dialing: self.dialing.clone(),
            })
    }
}
pub(super) struct DialPermit {
    key: String,
    dialing: Arc<Mutex<BTreeSet<String>>>,
}
impl Drop for DialPermit {
    fn drop(&mut self) {
        self.dialing.lock().unwrap().remove(&self.key);
    }
}

pub(super) fn retryable_connection_error(error: &anyhow::Error) -> bool {
    // A malformed authenticated packet remains a hard failure even when a
    // wrapper also carries an I/O-shaped error. Never classify by message text.
    let protocol_cause = |cause: &(dyn std::error::Error + 'static)| {
        cause.is::<serde_json::Error>() || cause.is::<snow::Error>()
    };
    if error.chain().any(|cause| {
        protocol_cause(cause)
            || cause
                .downcast_ref::<std::io::Error>()
                .and_then(std::io::Error::get_ref)
                .is_some_and(|inner| protocol_cause(inner))
    }) {
        return false;
    }
    error.chain().any(|cause| {
        cause.is::<tokio::time::error::Elapsed>()
            || cause.downcast_ref::<std::io::Error>().is_some_and(|error| {
                matches!(
                    error.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::BrokenPipe
                        | std::io::ErrorKind::NotConnected
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::ConnectionRefused
                        | std::io::ErrorKind::NetworkDown
                        | std::io::ErrorKind::NetworkUnreachable
                        | std::io::ErrorKind::HostUnreachable
                        | std::io::ErrorKind::AddrNotAvailable
                        | std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::WriteZero
                )
            })
    })
}

pub(super) fn closure_event(key: String, known: bool, error: anyhow::Error) -> Event {
    let reason = format!("{error:#}");
    if known && retryable_connection_error(&error) {
        Event::Reconnecting { key, reason }
    } else {
        Event::Error(reason)
    }
}

#[derive(Debug)]
pub(super) struct WorkspaceProtocolMismatch {
    pub(super) key: String,
    pub(super) address: SocketAddr,
    pub(super) version: String,
}

impl std::fmt::Display for WorkspaceProtocolMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Incompatible workspace protocol from Desk Switch {}",
            self.version
        )
    }
}
impl std::error::Error for WorkspaceProtocolMismatch {}

fn workspace_protocol(candidate: &Candidate) -> Option<u16> {
    // Version 0.9.0 introduced protocol 3 without advertising it in Noise.
    // Earlier releases cannot decode the first protocol 3 workspace frame.
    candidate
        .workspace_protocol
        .or_else(|| (candidate.version.app == "0.9.0").then_some(3))
}

pub(super) async fn setup(
    mut candidate: Candidate,
    local: Member,
    state: Workspace,
    intent: Intent,
    internal: Internal,
    dial: Option<DialPermit>,
    consent_owner: Option<String>,
) -> Result<()> {
    let peer = config::hex(&candidate.key);
    let mismatch = || WorkspaceProtocolMismatch {
        key: peer.clone(),
        address: candidate.address,
        version: candidate.version.app.clone(),
    };
    if workspace_protocol(&candidate) != Some(model::PROTOCOL) {
        return Err(mismatch().into());
    }
    let trusted = state.members.contains_key(&peer);
    let outgoing = candidate.outgoing;
    let noise = Arc::new(Mutex::new(candidate.noise));
    write_timed(
        &mut candidate.stream,
        &noise,
        &Packet::Hello {
            protocol: model::PROTOCOL,
            intent,
            workspace: trusted.then(|| state.workspace_id().to_owned()),
        },
        AUTH,
    )
    .await?;
    let Packet::Hello {
        protocol,
        intent: remote_intent,
        workspace,
    } = timeout(AUTH, read_packet(&mut candidate.stream, &noise)).await??
    else {
        bail!("Missing workspace handshake");
    };
    if protocol != model::PROTOCOL {
        return Err(mismatch().into());
    }
    let requested = if outgoing { intent } else { remote_intent };
    let mesh = trusted && workspace.as_deref() == Some(state.workspace_id());
    ensure!(
        !matches!(requested, Intent::Mesh) || mesh,
        "The saved computer belongs to a different workspace; invite it explicitly"
    );
    let controller = matches!(
        (outgoing, requested),
        (true, Intent::Invite) | (false, Intent::Join)
    );
    if !mesh {
        if controller {
            ensure!(
                state.hub == local.node.key,
                "Add computers through the workspace controller"
            );
        } else {
            ensure!(
                state.members.len() <= 1 || state.hub == peer,
                "Leave the existing workspace before joining another"
            );
        }
        let (accept, approved) = oneshot::channel();
        internal
            .send(Incoming::Consent {
                owner: consent_owner,
                request: Request {
                    id: candidate.connection,
                    name: candidate.name.clone(),
                    code: candidate.code.clone(),
                },
                accept,
            })
            .await?;
        let accepted = timeout(CONSENT_TIMEOUT, approved).await??;
        write_timed(
            &mut candidate.stream,
            &noise,
            &Packet::Decision(accepted),
            AUTH,
        )
        .await?;
        ensure!(accepted, "Workspace invitation declined");
        ensure!(
            matches!(
                timeout(CONSENT_TIMEOUT, read_packet(&mut candidate.stream, &noise)).await??,
                Packet::Decision(true)
            ),
            "Workspace invitation declined"
        );
    }
    let introduction = Packet::Introduction {
        member: Box::new(local),
        hub: state.hub.clone(),
        count: state.members.len(),
        workspace_id: state.workspace_id().to_owned(),
    };
    let (mut reader, mut writer) = candidate.stream.split();
    let (_, response) = timeout(AUTH, async {
        tokio::try_join!(
            write_packet(&mut writer, &noise, &introduction),
            read_packet(&mut reader, &noise),
        )
    })
    .await??;
    let Packet::Introduction {
        mut member,
        hub: remote_hub,
        count,
        workspace_id,
    } = response
    else {
        bail!("Missing approved workspace introduction");
    };
    ensure!(member.node.key == peer, "Computer identity mismatch");
    member.address = canonical_address(candidate.address);
    member.online = true;
    member.validate(&remote_hub)?;
    model::valid_key(&workspace_id)?;
    if mesh {
        ensure!(
            workspace_id == state.workspace_id(),
            "Workspace identity changed"
        );
    } else if !controller {
        ensure!(remote_hub == peer, "Connect to the workspace controller");
    } else if matches!(requested, Intent::Invite) {
        ensure!(
            count <= 1 || remote_hub == state.hub,
            "The invited computer already belongs to another workspace"
        );
    }
    candidate.noise = Arc::try_unwrap(noise)
        .map_err(|_| anyhow::anyhow!("Handshake still in use"))?
        .into_inner()
        .unwrap();
    internal
        .send(Incoming::Ready {
            candidate,
            member,
            controller,
            mesh,
            workspace_id,
            dial,
        })
        .await?;
    Ok(())
}

pub(super) fn dial(
    identity: &config::Identity,
    local: &Member,
    state: &Workspace,
    target: (SocketAddr, String),
    intent: Intent,
    internal: Internal,
    consent_owner: Option<String>,
) {
    let (address, expected) = target;
    let Some(permit) = internal.reserve_dial(&expected, address) else {
        return;
    };
    let identity = config::Identity {
        private: identity.private,
        public: identity.public,
    };
    let local = local.clone();
    let state = state.clone();
    tokio::spawn(async move {
        let result = async {
            let stream = timeout(AUTH, TcpStream::connect(address)).await??;
            let candidate = timeout(
                AUTH,
                workspace::net::authenticate(
                    stream,
                    &identity,
                    &local.node.name,
                    true,
                    (!expected.is_empty()).then_some(expected.as_str()),
                    local.address.port(),
                ),
            )
            .await??;
            setup(
                candidate,
                local,
                state,
                intent,
                internal.clone(),
                Some(permit),
                consent_owner,
            )
            .await
        }
        .await;
        if let Err(error) = result {
            let _ = internal.send(Incoming::DialFailed(expected, error)).await;
        }
    });
}
