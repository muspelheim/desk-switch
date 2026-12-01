//! Input activation, display targeting, and recovery after disconnects.

use super::{Key, Member, MonitorCommand, Workspace, monitor::now_ms};
use crate::group::layout::{self, DisplayTarget};
use anyhow::{Context, Result, ensure};

/// Leave time for the destination to prepare and the monitor writer to acknowledge.
const MONITOR_COMMAND_TIMEOUT_MS: u64 = 25_000;

impl Workspace {
    pub fn reconcile_input(&mut self) {
        if self.switch_pending() {
            return;
        }
        // Older workspaces stored only the active target. Preserve that choice
        // before a disconnected member forces borrowed input to fail open.
        if self.input_intent.is_none() {
            self.input_intent = self.active_input.clone();
        }
        let available = |key: &&Key| self.members.get(*key).is_some_and(Member::compatible);
        let intended = self
            .input_intent
            .as_ref()
            .filter(available)
            .filter(|key| self.members[*key].node.monitor_error.is_none())
            .cloned();
        let destination = intended
            .or_else(|| self.active_input.as_ref().filter(available).cloned())
            .or_else(|| self.plan().input);
        if self.active_input == destination {
            return;
        }
        let Some(activation) = self.activation.checked_add(1) else {
            return;
        };
        let Ok(revision) = self.next_revision() else {
            return;
        };
        self.active_input = destination.clone();
        self.active_input_entry = None;
        self.active_display = None;
        self.display_entry = None;
        self.activation = activation;
        self.revision = revision;
        if let Some(destination) = destination {
            // Restoring input never replays a physical monitor command. Its
            // last confirmed selection and any command result remain intact.
            self.members.get_mut(&destination).unwrap().input_ready = activation;
        }
    }
    pub fn activate_display(
        &mut self,
        requester: &str,
        target: DisplayTarget,
        entry: Option<crate::edge::Entry>,
    ) -> Result<()> {
        let native = layout::native_target(self, &target)?;
        let entry = entry.unwrap_or(crate::edge::Entry {
            screen: native.rect,
            geometry: native.epoch,
            side: crate::edge::Side::Left,
            position: u16::MAX / 2,
        });
        entry.validate()?;
        ensure!(
            entry.screen == native.rect && entry.geometry == native.epoch,
            "The destination display geometry changed"
        );
        let computer = target.computer().to_owned();
        let shared = matches!(&target, DisplayTarget::Shared { .. });
        self.activate_target(
            requester,
            &computer,
            None,
            shared,
            Some(target),
            Some(entry),
        )
    }

    pub fn activate(
        &mut self,
        requester: &str,
        destination: &str,
        position: Option<u16>,
    ) -> Result<()> {
        self.activate_target(requester, destination, position, true, None, None)
    }
    fn activate_target(
        &mut self,
        requester: &str,
        destination: &str,
        position: Option<u16>,
        shared: bool,
        target: Option<DisplayTarget>,
        entry: Option<crate::edge::Entry>,
    ) -> Result<()> {
        ensure!(
            !self.switch_pending(),
            "The previous switch is still finishing. Wait for the monitor before switching again."
        );
        let member = self
            .members
            .get(destination)
            .filter(|member| member.compatible())
            .context("The destination is offline or needs an update")?;
        let monitor = shared && self.settings.monitor_enabled && member.node.monitor.enabled;
        if monitor {
            self.monitor_input(destination)?;
        }
        // Even a matching target is a new explicit intent: F11 may have
        // released the native route while its controller was unreachable.
        // Physical monitor writes remain independently guarded below.
        let revision = self.next_revision()?;
        let activation = self
            .activation
            .checked_add(1)
            .context("Too many input switches")?;
        let explicit_pc_selection = target.is_none() && position.is_none();
        let repeated_pc_selection =
            explicit_pc_selection && self.active_input.as_deref() == Some(destination);
        let command = if monitor
            && (self.confirmed_monitor.as_deref() != Some(destination) || explicit_pc_selection)
        {
            let eligible = |key: &str| {
                self.members.get(key).is_some_and(|member| {
                    member.compatible()
                        && member.node.monitor.enabled
                        && !member.node.monitor.id.is_empty()
                })
            };
            // A new explicit click can follow a manual OSD change. When the
            // logical target is already selected, use the requesting display
            // connection rather than trusting its stale input confirmation.
            let writer = if repeated_pc_selection && eligible(requester) {
                requester
            } else {
                self.confirmed_monitor
                    .as_deref()
                    .filter(|key| eligible(key))
                    .unwrap_or(requester)
            };
            ensure!(
                eligible(writer),
                "Use a PC connected to the shared monitor to select its next input."
            );
            Some(MonitorCommand {
                id: activation,
                writer: writer.into(),
                destination: destination.into(),
                connection: self.members[writer].node.monitor.id.clone(),
                input: self.monitor_input(destination)?,
                deadline_ms: now_ms().saturating_add(MONITOR_COMMAND_TIMEOUT_MS),
                prepared: false,
                previous_input: self.active_input.clone().or_else(|| self.plan().input),
                interrupted: None,
                result: None,
            })
        } else {
            None
        };
        self.active_input = Some(destination.into());
        if self.edge_paused {
            self.edge_policy_revision = revision;
        }
        self.edge_paused = false;
        self.input_intent = Some(destination.into());
        self.active_input_entry = position;
        self.active_display = target;
        self.display_entry = entry;
        if monitor {
            self.active_monitor = Some(destination.into());
        }
        let member = self.members.get_mut(destination).unwrap();
        member.node.monitor_error = None;
        member.input_ready = if command.is_some() { 0 } else { activation };
        self.monitor_command = command;
        self.revision = revision;
        self.activation = activation;
        self.input_request = activation;
        Ok(())
    }

    /// Release borrowed input after its local fail-open, preserving the last
    /// physical monitor selection. Only an explicit Activate may request DDC.
    pub fn return_input(&mut self) -> Result<()> {
        ensure!(
            !self.switch_pending(),
            "The previous switch is still finishing. Wait for the monitor before switching again."
        );
        let source = self.plan().input;
        let revision = self.next_revision()?;
        let activation = self
            .activation
            .checked_add(1)
            .context("Too many input switches")?;
        self.active_input = source.clone();
        if self.edge_paused {
            self.edge_policy_revision = revision;
        }
        self.edge_paused = false;
        self.input_intent = source.clone();
        self.active_input_entry = None;
        self.active_display = None;
        self.display_entry = None;
        self.revision = revision;
        self.activation = activation;
        self.input_request = activation;
        if let Some(source) = source {
            self.members.get_mut(&source).unwrap().input_ready = activation;
        }
        Ok(())
    }
}
