//! Compute input, audio, microphone, and clipboard routes from workspace state.

use super::{Key, Member, Workspace};
use crate::workspace::{Selection, devices};
use std::net::SocketAddr;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Plan {
    pub input: Option<Key>,
    pub audio: Option<Key>,
    pub microphone: Option<devices::Binding>,
}
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Route {
    pub key: Key,
    pub address: SocketAddr,
}
impl From<&Member> for Route {
    fn from(member: &Member) -> Self {
        Self {
            key: member.node.key.clone(),
            address: member.address,
        }
    }
}
#[derive(Debug, Default)]
pub struct Routes {
    pub input_source: Option<Route>,
    pub input_targets: Vec<Route>,
    pub audio_output: Option<Route>,
    pub audio_sources: Vec<Route>,
    pub microphone_source: Option<Route>,
    pub microphone_targets: Vec<Route>,
    pub clipboard_peers: Vec<Route>,
}

impl Workspace {
    pub fn plan(&self) -> Plan {
        let ready = |member: &&Member| member.compatible() && member.node.hardware.known;
        let selected = |selection: &Selection, eligible: Vec<&Member>| -> Option<Key> {
            match selection {
                Selection::Computer(key) => eligible
                    .iter()
                    .any(|member| member.node.key == *key)
                    .then(|| key.clone()),
                Selection::Auto => eligible.first().map(|member| member.node.key.clone()),
            }
        };
        let inputs = self
            .members
            .values()
            .filter(ready)
            .filter(|member| {
                (!self.settings.keyboard_enabled
                    || (member.node.hardware.keyboard
                        && devices::selected(
                            &member.node.devices.keyboards,
                            member.preferences.devices.keyboard.as_deref(),
                        )
                        .is_some()))
                    && (!self.settings.mouse_enabled
                        || (member.node.hardware.mouse
                            && devices::selected(
                                &member.node.devices.mice,
                                member.preferences.devices.mouse.as_deref(),
                            )
                            .is_some()))
            })
            .collect::<Vec<_>>();
        let input = (self.settings.keyboard_enabled || self.settings.mouse_enabled)
            .then(|| selected(&self.settings.input, inputs))
            .flatten();
        let mut outputs = self
            .members
            .values()
            .filter(ready)
            .filter(|member| {
                !member.node.devices.speakers.is_empty()
                    && devices::selected(
                        &member.node.devices.speakers,
                        member.preferences.devices.speaker.as_deref(),
                    )
                    .is_some()
            })
            .collect::<Vec<_>>();
        outputs.sort_by(|a, b| {
            b.node
                .hardware
                .audio_score
                .cmp(&a.node.hardware.audio_score)
                .then_with(|| a.node.key.cmp(&b.node.key))
        });
        let audio = self
            .settings
            .audio_enabled
            .then(|| selected(&self.settings.audio, outputs))
            .flatten();
        let microphone = self
            .settings
            .microphone_enabled
            .then(|| self.settings.microphone_binding.clone())
            .flatten()
            .filter(|binding| {
                self.members.get(&binding.computer).is_some_and(|member| {
                    member.compatible()
                        && member
                            .node
                            .devices
                            .microphones
                            .iter()
                            .any(|device| device.id == binding.device)
                })
            });
        Plan {
            input,
            audio,
            microphone,
        }
    }
    pub fn bind_microphone(&mut self) {
        if !self.settings.microphone_enabled || self.settings.microphone_binding.is_some() {
            return;
        }
        let mut candidates = self
            .members
            .values()
            .filter(|member| member.compatible() && member.node.hardware.known)
            .filter(|member| match &self.settings.microphone {
                Selection::Auto => true,
                Selection::Computer(key) => member.node.key == *key,
            })
            .filter_map(|member| {
                devices::selected(
                    &member.node.devices.microphones,
                    member.preferences.devices.microphone.as_deref(),
                )
                .map(|device| (member, device))
            })
            .collect::<Vec<_>>();
        candidates.sort_by(|(a, _), (b, _)| {
            b.node
                .hardware
                .microphone_score
                .cmp(&a.node.hardware.microphone_score)
                .then_with(|| a.node.key.cmp(&b.node.key))
        });
        if let Some((member, device)) = candidates.first() {
            self.settings.microphone_binding = Some(devices::Binding {
                computer: member.node.key.clone(),
                device: device.id.clone(),
            });
        }
    }
    pub fn routes(&self, local: &str) -> Routes {
        let plan = self.plan();
        let compatible = |member: &&Member| member.compatible();
        let mut routes = Routes::default();
        if !self.members.get(local).is_some_and(Member::compatible) {
            return routes;
        }
        if plan.input.as_deref() == Some(local) {
            routes.input_targets = self
                .members
                .values()
                .filter(compatible)
                .filter(|member| member.node.key != local)
                .map(Route::from)
                .collect();
        } else if let Some(source) = plan.input.as_ref().and_then(|key| self.members.get(key)) {
            routes.input_source = Some(Route::from(source));
        }
        if plan.audio.as_deref() == Some(local) {
            routes.audio_sources = self
                .members
                .values()
                .filter(compatible)
                .filter(|member| member.node.key != local)
                .map(Route::from)
                .collect();
        } else if let Some(output) = plan.audio.as_ref().and_then(|key| self.members.get(key)) {
            routes.audio_output = Some(Route::from(output));
        }
        if let Some(binding) = &plan.microphone {
            if binding.computer == local {
                routes.microphone_targets = self
                    .members
                    .values()
                    .filter(compatible)
                    .filter(|member| {
                        member.node.key != local && member.node.hardware.microphone_receive
                    })
                    .map(Route::from)
                    .collect();
            } else if self
                .members
                .get(local)
                .is_some_and(|member| member.node.hardware.microphone_receive)
            {
                routes.microphone_source = self.members.get(&binding.computer).map(Route::from);
            }
        }
        if self.settings.clipboard_enabled
            && self.members.get(local).is_some_and(Member::compatible)
        {
            routes.clipboard_peers = self
                .members
                .values()
                .filter(compatible)
                .filter(|member| member.node.key != local)
                .map(Route::from)
                .collect();
        }
        routes
    }
}
