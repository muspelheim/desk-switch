//! Delivers direct commands without mutating replicated workspace state.

use super::Control;
use crate::group::{
    model::{self, Member},
    net::{
        Action, Event,
        connection::dial,
        links::send,
        protocol::{Intent, Packet, clipboard_data},
    },
};
use anyhow::{Result, bail, ensure};
use std::sync::Arc;

impl Control {
    pub(super) fn deliver_local(&self, source: &str, action: Action) -> Result<()> {
        let own = self.own.as_str();
        let state = &self.visible;
        ensure!(
            state.members.contains_key(source),
            "Unknown workspace member"
        );
        match action {
            Action::Invite { address, key } => {
                if !key.is_empty() {
                    model::valid_key(&key)?;
                }
                dial(
                    &self.identity,
                    &state.members[own],
                    state,
                    (address, key),
                    Intent::Invite,
                    self.internal.clone(),
                    (source != own).then(|| source.to_owned()),
                );
            }
            Action::Manage { target, message } => {
                message.validate()?;
                ensure!(
                    state.members.contains_key(&target),
                    "Unknown management destination"
                );
                if target == own {
                    self.notify.event(Event::Management {
                        source: source.into(),
                        message,
                    });
                } else {
                    send(
                        &self.links,
                        &target,
                        Packet::Management {
                            source: source.into(),
                            target: target.clone(),
                            message,
                        },
                    )?;
                }
            }
            Action::Update { target, message } => {
                message.validate()?;
                ensure!(
                    state.members.contains_key(&target),
                    "Unknown update destination"
                );
                if target == own {
                    if source != own {
                        send(
                            &self.links,
                            source,
                            Packet::UpdateAck {
                                source: own.into(),
                                target: source.into(),
                                message: message.clone(),
                            },
                        )?;
                    }
                    self.notify.event(Event::Update {
                        source: source.into(),
                        message,
                    });
                } else {
                    send(
                        &self.links,
                        &target,
                        Packet::Update {
                            source: source.into(),
                            target: target.clone(),
                            message,
                        },
                    )?;
                }
            }
            Action::Clipboard {
                mime,
                bytes,
                digest,
            } => {
                ensure!(state.settings.clipboard_enabled, "Shared clipboard is off");
                ensure!(
                    state.members.get(source).is_some_and(Member::compatible),
                    "The clipboard source is offline or needs an update"
                );
                clipboard_data(&mime, &bytes, &digest)?;
                if source != own {
                    self.notify.event(Event::Clipboard {
                        source: source.into(),
                        mime: mime.clone(),
                        bytes: bytes.clone(),
                        digest: digest.clone(),
                    });
                }
                let packet = Arc::new(Packet::Clipboard {
                    source: source.into(),
                    mime,
                    bytes,
                    digest,
                });
                for (key, session) in self.links.iter() {
                    if key != source && state.members.get(key).is_some_and(Member::compatible) {
                        session.clipboard.send_replace(Some(packet.clone()));
                    }
                }
            }
            _ => bail!("This action requires a workspace commit"),
        }
        Ok(())
    }
}
