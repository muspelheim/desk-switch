//! Resolve logical display bindings against exact native geometry.

use super::{super::model::Workspace, DisplayTarget};
use crate::edge::NativeScreen;
use anyhow::{Context, Result, ensure};

pub fn configured_shared(state: &Workspace, computer: &str) -> bool {
    state.members.get(computer).is_some_and(|member| {
        member.node.monitor.enabled
            && !member.node.monitor.id.is_empty()
            && member.node.monitor.input.is_some_and(|input| input != 0)
    })
}
pub fn shared_binding<'a>(
    state: &'a Workspace,
    computer: &str,
) -> Option<&'a crate::workspace::devices::Display> {
    let member = state.members.get(computer)?;
    let monitor = &member.node.monitor;
    configured_shared(state, computer)
        .then(|| {
            member
                .node
                .devices
                .displays
                .iter()
                .find(|display| display.id == monitor.id)
        })
        .flatten()
}
pub fn native_target<'a>(state: &'a Workspace, target: &DisplayTarget) -> Result<&'a NativeScreen> {
    let member = state
        .members
        .get(target.computer())
        .filter(|member| member.compatible())
        .context("The destination is offline or needs an update")?;
    let display = match target {
        DisplayTarget::Ordinary { display, .. } => {
            ensure!(
                shared_binding(state, target.computer()).is_none_or(|shared| shared.id != *display),
                "Use the shared monitor target for this display"
            );
            member
                .node
                .devices
                .displays
                .iter()
                .find(|found| found.id == *display)
                .context("The destination display is unavailable")?
        }
        DisplayTarget::Shared { .. } => shared_binding(state, target.computer())
            .context("Configure this computer's shared monitor connection first")?,
    };
    let native = display
        .native
        .as_ref()
        .context("Exact input geometry is unavailable for this display")?;
    native.validate()?;
    ensure!(
        member
            .node
            .devices
            .displays
            .iter()
            .filter_map(|display| display.native.as_ref())
            .filter(|found| found.rect == native.rect)
            .count()
            == 1,
        "The destination display geometry is ambiguous"
    );
    Ok(native)
}
