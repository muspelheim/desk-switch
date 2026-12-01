//! Adapts the desktop event and command queues to the workspace runtime.

use super::{Action, Event, coordination, storage::load};
use crate::{
    config,
    group::model::{Member, Workspace},
    workspace::{self, Node},
};
use anyhow::{Context, Result, ensure};
use eframe::egui;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex, mpsc},
};
use tokio::sync::mpsc as queue;

#[cfg(test)]
use super::protocol::Packet;

pub(super) enum Command {
    Action(Box<Action>),
    Disconnect,
    #[cfg(test)]
    Raw(String, Box<Packet>),
    #[cfg(test)]
    FailCommitPersistence(mpsc::Sender<()>),
}

pub struct Service {
    pub(super) commands: queue::Sender<Command>,
    pub(super) events: mpsc::Receiver<Event>,
    pub(super) snapshot: Arc<Mutex<Option<Box<Workspace>>>>,
    pub(super) clipboard: Arc<Mutex<Option<Event>>>,
    pub(super) clipboard_commands: Arc<ClipboardCommand>,
    pub(super) status_commands: Arc<StatusCommand>,
}
pub(super) type StatusUpdate = (Box<Node>, Option<workspace::AudioLevel>, u64);
#[derive(Default)]
pub(super) struct StatusCommand {
    pub(super) latest: Mutex<Option<StatusUpdate>>,
    pub(super) changed: tokio::sync::Notify,
}
#[derive(Default)]
pub(super) struct ClipboardCommand {
    pub(super) latest: Mutex<Option<Action>>,
    pub(super) changed: tokio::sync::Notify,
}
impl Service {
    pub fn start(dir: PathBuf, mut local: Member, port: u16, ctx: egui::Context) -> Result<Self> {
        let listener = crate::listen::wildcard_tcp(port, 16)?;
        let port = listener.local_addr()?.port();
        local.address.set_port(port);
        let mut state = load(&dir, local)?;
        let own = config::hex(&config::load_identity(&dir)?.public);
        for member in state.members.values_mut() {
            member.online = member.node.key == own;
        }
        state.validate()?;
        let (send, commands) = queue::channel(128);
        let (events_send, events) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(None));
        let clipboard = Arc::new(Mutex::new(None));
        let clipboard_commands = Arc::new(ClipboardCommand::default());
        let clipboard_worker = clipboard_commands.clone();
        let status_commands = Arc::new(StatusCommand::default());
        let status_worker = status_commands.clone();
        let notify = Notify {
            events: events_send,
            snapshot: snapshot.clone(),
            clipboard: clipboard.clone(),
            ctx,
        };
        std::thread::Builder::new()
            .name("Desk Switch workspace links".into())
            .spawn(move || {
                if let Err(error) = crate::runtime().and_then(|runtime| {
                    runtime.block_on(coordination::run(
                        listener,
                        dir,
                        state,
                        commands,
                        status_worker,
                        clipboard_worker,
                        notify.clone(),
                    ))
                }) {
                    notify.event(Event::Error(format!("{error:#}")));
                }
            })?;
        Ok(Self {
            commands: send,
            events,
            snapshot,
            clipboard,
            clipboard_commands,
            status_commands,
        })
    }
    pub fn action(&self, action: Action) -> Result<()> {
        if matches!(&action, Action::Clipboard { .. }) {
            ensure!(!self.commands.is_closed(), "The workspace is disconnected");
            *self.clipboard_commands.latest.lock().unwrap() = Some(action);
            self.clipboard_commands.changed.notify_one();
            return Ok(());
        }
        self.commands
            .try_send(Command::Action(Box::new(action)))
            .context("Workspace command queue is busy")?;
        Ok(())
    }
    pub fn publish(&self, node: Node, native: Option<workspace::AudioLevel>, ready: u64) {
        if self.commands.is_closed() {
            return;
        }
        *self.status_commands.latest.lock().unwrap() = Some((Box::new(node), native, ready));
        self.status_commands.changed.notify_one();
    }
    pub fn approve(&self, id: [u8; 32], accept: bool) -> Result<()> {
        self.action(Action::ApproveInvite { id, accept })
    }
    pub fn poll(&self) -> Vec<Event> {
        let mut events = self.events.try_iter().take(128).collect::<Vec<_>>();
        if let Some(state) = self.snapshot.lock().unwrap().take() {
            events.push(Event::State(state));
        }
        if let Some(clipboard) = self.clipboard.lock().unwrap().take() {
            events.push(clipboard);
        }
        events
    }
    pub fn stop(&self) {
        let _ = self.commands.try_send(Command::Disconnect);
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone)]
pub(super) struct Notify {
    pub(super) events: mpsc::Sender<Event>,
    pub(super) snapshot: Arc<Mutex<Option<Box<Workspace>>>>,
    pub(super) clipboard: Arc<Mutex<Option<Event>>>,
    pub(super) ctx: egui::Context,
}
impl Notify {
    pub(super) fn event(&self, event: Event) {
        if matches!(event, Event::Clipboard { .. }) {
            *self.clipboard.lock().unwrap() = Some(event);
        } else {
            let _ = self.events.send(event);
        }
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
    pub(super) fn state(&self, state: &Workspace) {
        *self.snapshot.lock().unwrap() = Some(Box::new(state.clone()));
        self.ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}
