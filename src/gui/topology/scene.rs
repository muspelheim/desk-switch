//! Workspace route data projected for the desktop and quick controls.

use crate::group::model::Workspace;
use crate::gui::view::WorkspaceVisual;
use crate::i18n::tr;

pub(in crate::gui) const PHONE_RELAY_CAPABILITY: &str = "Phone remote: available";

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::gui) struct Scene {
    pub(super) peers: Vec<Peer>,
    pub(super) phones: Vec<PhoneSource>,
    pub(super) ports: [Port; 5],
    pub(super) pending: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct PhoneSource {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) owner: String,
    pub(super) target: Option<String>,
    pub(super) connected: bool,
    pub(super) shared: bool,
    pub(super) keyboard: bool,
    pub(super) mouse: bool,
}
#[derive(Clone, Debug, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PhoneState {
    Shared,
    Local,
    Offline,
}
pub(in crate::gui) fn phone_id(id: &str) -> Option<(&str, PhoneState)> {
    let (key, state) = if let Some(key) = id.strip_prefix("desk-switch-phone:") {
        (key, PhoneState::Shared)
    } else if let Some(key) = id.strip_prefix("desk-switch-phone-local:") {
        (key, PhoneState::Local)
    } else {
        (
            id.strip_prefix("desk-switch-phone-offline:")?,
            PhoneState::Offline,
        )
    };
    crate::group::model::valid_key(key).ok()?;
    Some((key, state))
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Peer {
    pub(super) key: String,
    pub(super) name: String,
    pub(super) platform: String,
    pub(super) online: bool,
    pub(super) available: bool,
    pub(super) host: bool,
    pub(super) active: bool,
    pub(super) local: bool,
    pub(super) color_index: usize,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Port {
    pub(super) source: Option<String>,
    pub(super) destinations: Vec<String>,
    pub(super) caption: String,
    pub(super) muted: bool,
    pub(super) error: bool,
}

impl Scene {
    pub(in crate::gui) fn from_workspace(state: &Workspace, local: &str) -> Self {
        let plan = state.plan();
        let visual = WorkspaceVisual::from_plan(state, &plan);
        let host = plan
            .input
            .as_deref()
            .or(plan.audio.as_deref())
            .unwrap_or(&state.hub);
        let peers = state
            .members
            .values()
            .enumerate()
            .map(|(index, member)| Peer {
                key: member.node.key.clone(),
                name: member.node.name.clone(),
                platform: member.node.diagnostics.platform.clone(),
                online: member.online,
                available: member.compatible(),
                host: member.node.key == host,
                active: visual.input_target.as_ref() == Some(&member.node.key),
                local: member.node.key == local,
                color_index: index,
            })
            .collect();
        // Device order is shared by both views: sound, display, keyboard, mouse, mic.
        let ports = std::array::from_fn(|index| {
            if index == 1 {
                if !state.settings.monitor_enabled {
                    return Port::default();
                }
                let source = state
                    .members
                    .get(host)
                    .filter(|m| m.compatible() && m.node.monitor.enabled)
                    .or_else(|| {
                        state
                            .members
                            .values()
                            .find(|m| m.compatible() && m.node.monitor.enabled)
                    });
                let current = state
                    .confirmed_monitor
                    .as_ref()
                    .and_then(|key| state.members.get(key))
                    .filter(|m| m.compatible());
                return Port {
                    source: source.map(|m| m.node.key.clone()),
                    destinations: current
                        .filter(|m| source.is_some_and(|s| s.node.key != m.node.key))
                        .map(|m| vec![m.node.key.clone()])
                        .unwrap_or_default(),
                    caption: if state.switch_pending() {
                        tr("Switching…")
                    } else {
                        current
                            .map(|m| m.node.name.clone())
                            .unwrap_or_else(|| tr("Not connected"))
                    },
                    error: state.monitor_command.as_ref().is_some_and(|c| {
                        c.interrupted.is_some()
                            || c.result.as_ref().is_some_and(|r| r.error.is_some())
                    }),
                    muted: false,
                };
            }
            let device_index = [2, 0, 0, 1, 3][index];
            let source = visual.devices[device_index].as_ref();
            let destinations = state
                .members
                .values()
                .filter(|m| {
                    m.compatible()
                        && source.is_some_and(|s| s.key != m.node.key)
                        && visual.member_devices(state, &m.node.key)[device_index].is_some()
                })
                .map(|m| m.node.key.clone())
                .collect();
            Port {
                source: source.map(|s| s.key.clone()),
                caption: source
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| tr("Not shared")),
                muted: source.is_some_and(|s| s.muted),
                destinations,
                error: false,
            }
        });
        let mut phones = std::collections::BTreeMap::<(String, String), PhoneSource>::new();
        for member in state.members.values() {
            for (keyboard, devices) in [
                (true, &member.node.devices.keyboards),
                (false, &member.node.devices.mice),
            ] {
                for device in devices {
                    let Some((key, status)) = phone_id(&device.id) else {
                        continue;
                    };
                    let shared = matches!(status, PhoneState::Shared);
                    let connected = !matches!(status, PhoneState::Offline) && member.compatible();
                    let selected = if shared {
                        state
                            .active_input
                            .as_ref()
                            .or(state.confirmed_monitor.as_ref())
                            .unwrap_or(&member.node.key)
                    } else {
                        &member.node.key
                    };
                    let target =
                        if connected {
                            state
                                .members
                                .get(selected)
                                .filter(|target| {
                                    target.compatible()
                                        && (!shared
                                            || !state.switch_pending()
                                                && target.input_ready == state.activation
                                                && target.node.monitor_error.is_none()
                                                && (selected == &member.node.key
                                                    || target.node.diagnostics.logs.iter().any(
                                                        |line| line == PHONE_RELAY_CAPABILITY,
                                                    )))
                                })
                                .map(|target| target.node.key.clone())
                        } else {
                            None
                        };
                    let phone = phones
                        .entry((member.node.key.clone(), key.to_owned()))
                        .or_insert_with(|| PhoneSource {
                            key: key.to_owned(),
                            name: device.name.clone(),
                            owner: member.node.key.clone(),
                            target,
                            connected,
                            shared,
                            keyboard: false,
                            mouse: false,
                        });
                    if keyboard {
                        phone.keyboard = true;
                    } else {
                        phone.mouse = true;
                    }
                }
            }
        }
        Self {
            peers,
            phones: phones.into_values().collect(),
            ports,
            pending: state.switch_pending(),
        }
    }
    pub(super) fn phone_shares(&self, index: usize) -> bool {
        self.phones.iter().any(|phone| {
            phone.connected
                && phone.shared
                && phone.target.is_some()
                && ((index == 2 && phone.keyboard) || (index == 3 && phone.mouse))
        })
    }
}
