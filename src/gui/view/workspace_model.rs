//! Presentation model for the effective device routes in a workspace.

use crate::group::model::{Plan, Workspace};
use crate::lifecycle::InputStatus::{Here, Peer};

#[derive(Clone, Debug, PartialEq)]
pub(in crate::gui) struct DeviceSource {
    pub(in crate::gui) key: String,
    pub(in crate::gui) name: String,
    pub(super) color_index: usize,
    pub(in crate::gui) muted: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::gui) struct WorkspaceVisual {
    pub(in crate::gui) devices: [Option<DeviceSource>; 4],
    pub(in crate::gui) input_target: Option<String>,
}
impl WorkspaceVisual {
    pub(in crate::gui) fn from_workspace(state: &Workspace) -> Self {
        Self::from_plan(state, &state.plan())
    }

    pub(in crate::gui) fn from_plan(state: &Workspace, plan: &Plan) -> Self {
        let source = |key: &str, muted| {
            state
                .members
                .iter()
                .enumerate()
                .find(|(_, (member_key, _))| member_key.as_str() == key)
                .map(|(color_index, (key, member))| DeviceSource {
                    key: key.clone(),
                    name: member.node.name.clone(),
                    color_index,
                    muted,
                })
        };
        let input = plan.input.as_deref().and_then(|key| source(key, false));
        let input_target = plan.input.as_ref().and_then(|source| {
            if state.members.get(source)?.node.input != Some(Peer) {
                return Some(source.clone());
            }
            // The requested target can change before the native handoff or
            // return has finished. Only show a receiver confirmed by both PCs.
            let mut receivers = state.members.iter().filter(|(key, member)| {
                *key != source && member.compatible() && member.node.input == Some(Here)
            });
            let (key, _) = receivers.next()?;
            receivers.next().is_none().then(|| key.clone())
        });
        let audio = plan.audio.as_deref().and_then(|key| {
            let member = state.members.get(key)?;
            let level = member
                .native_output
                .or(member.preferences.output)
                .unwrap_or_default();
            source(key, level.muted || level.volume == 0)
        });
        let microphone = plan.microphone.as_ref().and_then(|binding| {
            source(
                &binding.computer,
                state.settings.microphone_level.muted
                    || state.settings.microphone_level.volume == 0,
            )
        });
        Self {
            devices: [
                state
                    .settings
                    .keyboard_enabled
                    .then(|| input.clone())
                    .flatten(),
                state.settings.mouse_enabled.then_some(input).flatten(),
                audio,
                microphone,
            ],
            input_target,
        }
    }

    pub(in crate::gui) fn member_devices(
        &self,
        state: &Workspace,
        key: &str,
    ) -> [Option<DeviceSource>; 4] {
        let Some(member) = state.members.get(key).filter(|member| member.compatible()) else {
            return Default::default();
        };
        let [keyboard, mouse, audio, microphone] = &self.devices;
        let input = |source: &Option<DeviceSource>| {
            if self.input_target.as_deref() == Some(key) {
                source.clone()
            } else {
                None
            }
        };
        // Every compatible computer sends to the selected output.
        let audio = audio.clone().map(|mut source| {
            if source.key != key {
                let relative = member.preferences.audio;
                source.muted |= relative.muted || relative.volume == 0;
            }
            source
        });
        let microphone = microphone
            .as_ref()
            .filter(|source| source.key == key || member.node.hardware.microphone_receive)
            .cloned();
        [input(keyboard), input(mouse), audio, microphone]
    }
}

#[cfg(test)]
#[path = "workspace_model_tests.rs"]
mod tests;
