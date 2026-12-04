use super::{
    Action, Desktop,
    splash::Splash,
    view::{palette, primary_button},
};
use crate::workspace::{AudioLevel, Plan};
use eframe::egui::{self, Color32, Pos2, RichText, Vec2};
use std::sync::{Arc, Mutex, mpsc::Sender};
#[cfg(any(windows, target_os = "linux"))]
use std::time::Instant;

const WIDTH: f32 = 420.0;
const HEIGHT: f32 = 748.0;
pub(super) fn preferred_size() -> Vec2 {
    egui::vec2(WIDTH, HEIGHT)
}
#[cfg(debug_assertions)]
pub(super) static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub fn id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("desk-switch-quick-controls")
}

#[derive(Clone, Copy, PartialEq)]
pub enum Device {
    Audio,
    Keyboard,
    Mouse,
    Microphone,
}
#[derive(Clone, Copy, PartialEq)]
pub enum Command {
    Toggle(Device, bool),
    Level { remote: bool, level: AudioLevel },
    GroupLevel { key: [u8; 32], level: AudioLevel },
    Target([u8; 32]),
    EdgePause(bool),
    LocalSharingPause(bool),
}

#[derive(Clone, Default, PartialEq)]
struct Snapshot {
    scene: super::topology::Scene,
    visual: super::view::WorkspaceVisual,
    targets: Vec<([u8; 32], String, bool)>,
    connected: bool,
    can_switch: bool,
    can_edit: bool,
    edge_available: bool,
    edge_paused: bool,
    monitor: bool,
    target: String,
    peer: String,
    output: String,
    audio: bool,
    keyboard: bool,
    mouse: bool,
    microphone: bool,
    local_sharing_pause: Option<bool>,
    can_disable_keyboard: bool,
    can_disable_mouse: bool,
    levels: Vec<Level>,
    notice: String,
    transfers: usize,
}
#[derive(Clone, PartialEq)]
struct Level {
    group_key: Option<[u8; 32]>,
    name: String,
    remote: bool,
    system: bool,
    value: AudioLevel,
    color: Option<Color32>,
}
struct State {
    open: bool,
    splash: Option<Splash>,
    seen_focus: bool,
    placement: egui::Rect,
    snapshot: Snapshot,
}
pub struct Popup {
    state: Arc<Mutex<State>>,
    send: Sender<Action>,
}
impl Popup {
    #[cfg(any(windows, debug_assertions))]
    pub(super) fn sender(&self) -> Sender<Action> {
        self.send.clone()
    }
    pub fn new(send: Sender<Action>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State {
                open: false,
                splash: None,
                seen_focus: false,
                placement: egui::Rect::from_min_size(Pos2::ZERO, preferred_size()),
                snapshot: Snapshot::default(),
            })),
            send,
        }
    }
    pub fn open(&self, ctx: &egui::Context, x: i32, y: i32, animate: bool) {
        let mut state = self.state.lock().unwrap();
        if state.open {
            state.open = false;
            state.splash = None;
            ctx.send_viewport_cmd_to(id(), egui::ViewportCommand::Close);
        } else {
            state.open = true;
            state.splash = animate.then(Splash::new).flatten();
            #[cfg(any(windows, target_os = "linux"))]
            super::geometry::set_tray_anchor(ctx, x, y);
            #[cfg(target_os = "linux")]
            super::linux_activation::request(super::linux_activation::Role::Quick);
            state.seen_focus = false;
            state.placement = position(ctx, x, y);
        }
        ctx.request_repaint_of(eframe::egui::ViewportId::ROOT);
    }
    pub fn close(&self, ctx: &egui::Context) {
        let was_open = {
            let mut state = self.state.lock().unwrap();
            let open = state.open;
            state.open = false;
            state.splash = None;
            open
        };
        if was_open {
            ctx.send_viewport_cmd_to(id(), egui::ViewportCommand::Close);
        }
    }
    pub fn repaint(&self, ctx: &egui::Context) {
        if self.state.lock().unwrap().open {
            ctx.request_repaint_of(id());
        }
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn frame_presented(&self, ctx: &egui::Context, at: Instant) {
        if let Some(splash) = &mut self.state.lock().unwrap().splash {
            splash.start_after_present(ctx, id(), at);
        }
    }
}

fn fitted(anchor: Pos2, bounds: egui::Rect) -> egui::Rect {
    let margin = egui::vec2(8.0, 8.0).min(bounds.size() * 0.25);
    let available = egui::Rect::from_min_max(bounds.min + margin, bounds.max - margin);
    let size = preferred_size().min(available.size());
    let x = (anchor.x - 24.0).clamp(available.left(), available.right() - size.x);
    let preferred = if anchor.y - available.top() > size.y + 12.0 {
        anchor.y - size.y - 12.0
    } else {
        anchor.y + 12.0
    };
    let y = preferred.clamp(available.top(), available.bottom() - size.y);
    egui::Rect::from_min_size(egui::pos2(x, y), size)
}
fn position(ctx: &egui::Context, x: i32, y: i32) -> egui::Rect {
    #[cfg(target_os = "macos")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        // AppKit points and CoreGraphics screen pixels differ on Retina. Read
        // the logical mouse/work area here rather than using tray-icon's
        // physical coordinates with the focused root window's scale factor.
        let screens = objc2_app_kit::NSScreen::screens(mtm);
        if let Some(primary) = screens.firstObject() {
            let frame = primary.frame();
            let top = frame.origin.y + frame.size.height;
            let mouse = objc2_app_kit::NSEvent::mouseLocation();
            if let Some(screen) = screens.iter().find(|screen| {
                let frame = screen.frame();
                mouse.x >= frame.origin.x
                    && mouse.x < frame.origin.x + frame.size.width
                    && mouse.y >= frame.origin.y
                    && mouse.y < frame.origin.y + frame.size.height
            }) {
                let area = screen.visibleFrame();
                return fitted(
                    egui::pos2(mouse.x as f32, (top - mouse.y) as f32),
                    egui::Rect::from_min_size(
                        egui::pos2(
                            area.origin.x as f32,
                            (top - area.origin.y - area.size.height) as f32,
                        ),
                        egui::vec2(area.size.width as f32, area.size.height as f32),
                    ),
                );
            }
        }
    }
    #[cfg(windows)]
    // SAFETY: the calls below only read the cursor position and the monitor
    // metrics of the current desktop.
    unsafe {
        use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*, UI::HiDpi::*};
        let point = POINT { x, y };
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (mut dpi_x, mut dpi_y) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
        let scale = dpi_x.max(96) as f32 / 96.0;
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let work = info.rcWork;
            return fitted(
                egui::pos2(x as f32 / scale, y as f32 / scale),
                egui::Rect::from_min_max(
                    egui::pos2(work.left as f32 / scale, work.top as f32 / scale),
                    egui::pos2(work.right as f32 / scale, work.bottom as f32 / scale),
                ),
            );
        }
    }
    let size = ctx
        .input(|i| i.viewport().monitor_size)
        .unwrap_or(egui::vec2(1920.0, 1080.0));
    fitted(
        egui::pos2(x as f32, y as f32),
        egui::Rect::from_min_size(Pos2::ZERO, size),
    )
}

impl Desktop {
    pub(super) fn quick_action(&mut self, command: Command) {
        if let Command::LocalSharingPause(paused) = command {
            self.prefs.pause_local_sharing = paused;
            let result = self.prefs.save(&self.dir);
            if !paused && result.is_err() {
                self.prefs.pause_local_sharing = true;
            }
            self.message(
                result,
                if paused {
                    "Sharing paused on this computer."
                } else {
                    "Sharing resumed on this computer."
                },
            );
            return;
        }
        if let Some(state) = self.group.workspace.clone() {
            use crate::group::net::Action as GroupAction;
            if !self.group.writable() {
                self.notice = Some((
                    "Connect another saved computer to change shared settings.".into(),
                    true,
                ));
                return;
            }
            match command {
                Command::EdgePause(paused) => self.group_action(GroupAction::EdgePause(paused)),
                Command::Toggle(device, enabled) => {
                    let mut value = state.settings.clone();
                    match device {
                        Device::Audio => value.audio_enabled = enabled,
                        Device::Keyboard => value.keyboard_enabled = enabled,
                        Device::Mouse => value.mouse_enabled = enabled,
                        Device::Microphone => {
                            value.microphone_enabled = enabled;
                            value.microphone_binding = None;
                        }
                    }
                    self.group_action(GroupAction::Settings {
                        expected: state.revision,
                        value,
                    });
                }
                Command::GroupLevel { key, level } => {
                    if let Some(member) = state.members.get(&crate::config::hex(&key)) {
                        let mut value = member.preferences.clone();
                        if state.plan().audio.as_ref() == Some(&member.node.key) {
                            value.output = Some(level);
                        } else {
                            value.audio = level;
                        }
                        self.group_action(GroupAction::Member {
                            key: member.node.key.clone(),
                            expected: member.preferences.clone(),
                            value,
                        });
                    }
                }
                Command::Target(key) => {
                    self.group_action(GroupAction::Activate {
                        key: crate::config::hex(&key),
                    });
                }
                Command::Level { .. } | Command::LocalSharingPause(_) => {}
            }
            return;
        }
        let local = self.local_node();
        match command {
            Command::Toggle(Device::Keyboard, false)
                if self
                    .pair
                    .remote
                    .as_ref()
                    .is_some_and(|remote| !Plan::can_disable(&local, remote, true)) =>
            {
                return;
            }
            Command::Toggle(Device::Mouse, false)
                if self
                    .pair
                    .remote
                    .as_ref()
                    .is_some_and(|remote| !Plan::can_disable(&local, remote, false)) =>
            {
                return;
            }
            Command::Toggle(device, enabled) => match device {
                Device::Audio => self.prefs.workspace.shared.audio_enabled = enabled,
                Device::Keyboard => self.prefs.workspace.shared.keyboard_enabled = enabled,
                Device::Mouse => self.prefs.workspace.shared.mouse_enabled = enabled,
                Device::Microphone => {
                    self.prefs.workspace.shared.microphone_enabled = enabled;
                    self.prefs.workspace.shared.microphone_binding = None;
                }
            },
            Command::Level { remote, level } => {
                if level.volume > 100 {
                    return;
                }
                let key = if remote {
                    self.pair.remote.as_ref().map(|node| node.key.clone())
                } else {
                    Some(self.public_key.clone())
                };
                let Some(key) = key else { return };
                self.prefs.workspace.shared.audio_levels.insert(key, level);
            }
            Command::GroupLevel { .. }
            | Command::Target(_)
            | Command::EdgePause(_)
            | Command::LocalSharingPause(_) => {}
        }
        self.shared_changed();
    }
    pub(super) fn quick_popup(&mut self, ctx: &egui::Context) {
        let open = self.quick.state.lock().unwrap().open;
        if !open || self.quitting {
            return;
        }
        let local = self.local_node();
        let remote = self.pair.remote.as_ref();
        let shared = &self.prefs.workspace.shared;
        let output = self
            .pair
            .plan
            .as_ref()
            .and_then(|p| p.audio_output.as_deref());
        let mut snapshot = Snapshot {
            connected: self.pair.synced,
            can_switch: self.input_switch_ready() || self.monitor_switch_ready(),
            can_edit: true,
            monitor: self.monitor_switch_ready(),
            target: self
                .pair
                .plan
                .as_ref()
                .and_then(|p| p.input_source.as_deref())
                .map(|source| {
                    let here = if source == local.key {
                        local.input != Some(crate::lifecycle::InputStatus::Peer)
                    } else {
                        local.input == Some(crate::lifecycle::InputStatus::Here)
                    };
                    if here {
                        local.name.clone()
                    } else {
                        remote.map(|n| n.name.clone()).unwrap_or_default()
                    }
                })
                .unwrap_or_default(),
            peer: remote
                .map(|n| n.name.clone())
                .unwrap_or_else(|| crate::i18n::tr("No paired computer")),
            output: output
                .and_then(|key| {
                    [Some(&local), remote]
                        .into_iter()
                        .flatten()
                        .find(|n| n.key == key)
                })
                .map(|n| n.hardware.audio_name.clone())
                .unwrap_or_default(),
            audio: shared.audio_enabled,
            keyboard: shared.keyboard_enabled,
            mouse: shared.mouse_enabled,
            microphone: shared.microphone_enabled,
            can_disable_keyboard: remote.is_none_or(|r| Plan::can_disable(&local, r, true)),
            can_disable_mouse: remote.is_none_or(|r| Plan::can_disable(&local, r, false)),
            notice: self
                .notice
                .as_ref()
                .filter(|(_, error)| *error)
                .map(|(text, _)| text.clone())
                .unwrap_or_default(),
            ..Default::default()
        };
        for (node, is_remote) in [(Some(&local), false), (remote, true)] {
            if let Some(node) = node {
                snapshot.levels.push(Level {
                    group_key: None,
                    name: node.name.clone(),
                    remote: is_remote,
                    system: output == Some(node.key.as_str()),
                    value: shared.audio_level(&node.key),
                    color: None,
                });
            }
        }
        if let Some(workspace) = &self.group.workspace {
            let plan = workspace.plan();
            snapshot.scene = super::topology::Scene::from_workspace(workspace, &self.public_key);
            snapshot.visual = super::view::WorkspaceVisual::from_workspace(workspace);
            snapshot.transfers = self
                .transfer_snapshot()
                .iter()
                .filter(|transfer| super::transfer::active(transfer))
                .count();
            snapshot.connected = workspace
                .members
                .values()
                .filter(|member| member.online)
                .count()
                > 1;
            snapshot.can_switch = workspace
                .members
                .values()
                .filter(|member| member.compatible())
                .count()
                > 1
                && self.group.writable()
                && !workspace.switch_pending();
            snapshot.can_edit = self.group.writable();
            snapshot.edge_available = workspace.settings.edge;
            snapshot.edge_paused = workspace.edge_paused;
            snapshot.audio = workspace.settings.audio_enabled;
            snapshot.keyboard = workspace.settings.keyboard_enabled;
            snapshot.mouse = workspace.settings.mouse_enabled;
            snapshot.microphone = workspace.settings.microphone_enabled;
            snapshot.local_sharing_pause = Some(self.prefs.pause_local_sharing);
            snapshot.monitor = false;
            snapshot.peer = format!(
                "{} {}",
                workspace
                    .members
                    .values()
                    .filter(|member| member.online)
                    .count(),
                crate::i18n::tr("computers connected")
            );
            snapshot.target = snapshot
                .visual
                .input_target
                .as_ref()
                .and_then(|key| workspace.members.get(key))
                .map(|member| member.node.name.clone())
                .unwrap_or_default();
            snapshot.output = plan
                .audio
                .as_ref()
                .and_then(|key| workspace.members.get(key))
                .map(|member| member.node.hardware.audio_name.clone())
                .unwrap_or_default();
            snapshot.levels.clear();
            for (index, member) in workspace.members.values().enumerate() {
                let Ok(key) = crate::config::key(&member.node.key) else {
                    continue;
                };
                snapshot.targets.push((
                    key,
                    member.node.name.clone(),
                    member.compatible() && self.group.writable() && !workspace.switch_pending(),
                ));
                let system = plan.audio.as_ref() == Some(&member.node.key);
                snapshot.levels.push(Level {
                    group_key: Some(key),
                    name: member.node.name.clone(),
                    remote: member.node.key != self.public_key,
                    system,
                    value: if system {
                        member
                            .native_output
                            .or(member.preferences.output)
                            .unwrap_or_default()
                    } else {
                        member.preferences.audio
                    },
                    color: Some(super::view::peer_color(index)),
                });
            }
            snapshot.can_disable_keyboard = workspace
                .active_input
                .as_ref()
                .and_then(|key| workspace.members.get(key))
                .is_none_or(|member| {
                    plan.input.as_ref() == Some(&member.node.key) || member.node.hardware.keyboard
                });
            snapshot.can_disable_mouse = workspace
                .active_input
                .as_ref()
                .and_then(|key| workspace.members.get(key))
                .is_none_or(|member| {
                    plan.input.as_ref() == Some(&member.node.key) || member.node.hardware.mouse
                });
        }
        let placement = {
            let mut state = self.quick.state.lock().unwrap();
            if state.snapshot != snapshot {
                state.snapshot = snapshot;
                ctx.request_repaint_of(id());
            }
            state.placement
        };
        let state = self.quick.state.clone();
        let send = self.quick.send.clone();
        let root = ctx.clone();
        #[cfg(debug_assertions)]
        let probing = std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some();
        #[cfg(not(debug_assertions))]
        let probing = false;
        #[cfg(debug_assertions)]
        if self.preview_popup {
            return;
        }
        ctx.show_viewport_deferred(
            id(),
            egui::ViewportBuilder::default()
                .with_title("Desk Switch quick controls")
                .with_inner_size(placement.size())
                .with_position(if probing {
                    egui::pos2(-14_000.0, -14_000.0)
                } else {
                    placement.min
                })
                .with_decorations(false)
                .with_resizable(false)
                .with_taskbar(false)
                .with_always_on_top()
                .with_active(!probing),
            move |ui, _| {
                let (snapshot, close, splash) = {
                    let mut state = state.lock().unwrap();
                    let focused = ui.ctx().input(|i| i.viewport().focused);
                    if focused == Some(true) {
                        state.seen_focus = true;
                    }
                    let close = ui.ctx().input(|i| {
                        i.viewport().close_requested()
                            || (state.splash.is_none() && i.key_pressed(egui::Key::Escape))
                    }) || (!probing && state.seen_focus && focused == Some(false));
                    let frame = state
                        .splash
                        .as_mut()
                        .and_then(|splash| splash.next(ui.ctx()));
                    if frame.is_none() || close {
                        state.splash = None;
                    }
                    let splash = state.splash.clone().zip(frame);
                    (state.snapshot.clone(), close, splash)
                };
                if close {
                    state.lock().unwrap().open = false;
                    ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
                    root.request_repaint_of(egui::ViewportId::ROOT);
                    return;
                }
                // The controls stay unbuilt behind the scene until just before the iris opens onto them.
                if let Some((splash, frame)) = &splash
                    && !frame.builds_workspace()
                {
                    splash.paint(ui, *frame);
                    return;
                }
                let popup_ctx = ui.ctx().clone();
                content(ui, &snapshot, |action| {
                    if matches!(
                        action,
                        Action::QuickClose
                            | Action::OpenFromTray
                            | Action::Quit
                            | Action::FileTransfers
                    ) {
                        state.lock().unwrap().open = false;
                        popup_ctx.send_viewport_cmd_to(id(), egui::ViewportCommand::Close);
                    }
                    super::tray::dispatch(&send, &root, action);
                });
                if let Some((splash, frame)) = splash {
                    splash.paint(ui, frame);
                }
            },
        );
    }
    #[cfg(debug_assertions)]
    pub(super) fn quick_preview(&mut self, ui: &mut egui::Ui) {
        self.quick.state.lock().unwrap().open = true;
        self.quick_popup(ui.ctx());
        let snapshot = self.quick.state.lock().unwrap().snapshot.clone();
        let mut commands = Vec::new();
        content(ui, &snapshot, |action| commands.push(action));
        for action in commands {
            self.action(action, ui.ctx());
        }
    }
}

fn content(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    mut send: impl FnMut(Action),
) -> [egui::Rect; 2] {
    #[cfg(debug_assertions)]
    FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
    ui.spacing_mut().slider_width = 175.0;
    ui.spacing_mut().interact_size.y = 28.0;
    egui::Frame::new()
        .fill(ui.visuals().window_fill())
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("×").clicked() {
                        send(Action::QuickClose);
                    }
                    let (rect, handle) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                        egui::Sense::drag(),
                    );
                    let handle = handle
                        .on_hover_cursor(egui::CursorIcon::Grab)
                        .on_hover_text(crate::i18n::tr("Drag to move"));
                    let painter = ui.painter_at(rect);
                    let center = rect.left_center() + egui::vec2(4.0, 0.0);
                    for y in [-4.0, 0.0, 4.0] {
                        for x in [-2.0, 2.0] {
                            painter.circle_filled(
                                center + egui::vec2(x, y),
                                1.0,
                                ui.visuals().weak_text_color(),
                            );
                        }
                    }
                    painter.text(
                        rect.left_center() + egui::vec2(14.0, 0.0),
                        egui::Align2::LEFT_CENTER,
                        "Desk Switch",
                        egui::FontId::proportional(19.0),
                        ui.visuals().text_color(),
                    );
                    if handle.drag_started_by(egui::PointerButton::Primary) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                });
            });
            let bounds = ui.max_rect().intersect(ui.clip_rect());
            let spacing = ui.spacing();
            let row_height = spacing.interact_size.y.max(
                (ui.text_style_height(&egui::TextStyle::Button) + 2.0 * spacing.button_padding.y)
                    .ceil(),
            );
            let buttons = egui::Rect::from_min_max(
                egui::pos2(bounds.left(), bounds.bottom() - row_height),
                bounds.right_bottom(),
            );
            let mut footer_bounds = bounds;
            footer_bounds.max.y = buttons.top() - spacing.item_spacing.y;
            let actions = footer_actions(ui, buttons, &mut send);
            let mut footer_ui = ui.new_child(
                egui::UiBuilder::new()
                    .id_salt("quick-controls-footer")
                    .max_rect(footer_bounds)
                    .layout(egui::Layout::bottom_up(egui::Align::Min)),
            );
            if snapshot.transfers > 0
                && footer_ui
                    .button(crate::i18n::tr(format!(
                        "Transfers · {}",
                        snapshot.transfers
                    )))
                    .clicked()
            {
                send(Action::FileTransfers);
            }
            footer_ui.add(egui::Separator::default().spacing(6.0));
            let max_body =
                (footer_ui.min_rect().top() - ui.cursor().top() - ui.spacing().item_spacing.y)
                    .max(0.0);
            egui::ScrollArea::vertical()
                .id_salt("quick-controls-body")
                .min_scrolled_height(0.0)
                .max_height(max_body)
                .auto_shrink([false, false])
                .show(ui, |ui| body(ui, snapshot, &mut send));
            ui.expand_to_include_rect(bounds);
            actions
        })
        .inner
}

fn body(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    send: &mut impl FnMut(Action),
) -> (egui::Response, Option<egui::Response>) {
    let tr = crate::i18n::tr;
    ui.horizontal(|ui| {
        let color = if snapshot.connected {
            palette(ui).success
        } else {
            ui.visuals().weak_text_color()
        };
        let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 18.0), egui::Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.0, color);
        ui.add(egui::Label::new(&snapshot.peer).truncate());
    });
    if let Some(key) = super::topology::show(
        ui,
        &snapshot.scene,
        super::topology::Density::Tray,
        snapshot.can_switch,
    ) && let Ok(key) = crate::config::key(&key)
    {
        send(Action::Quick(Command::Target(key)));
    }
    if !snapshot.target.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(format!("{} · {}", tr("Input"), snapshot.target))
                    .small()
                    .color(ui.visuals().weak_text_color()),
            )
            .truncate(),
        );
    }
    if !snapshot.targets.is_empty() && snapshot.scene == super::topology::Scene::default() {
        egui::ComboBox::from_id_salt("quick-input-target")
            .width(ui.available_width())
            .selected_text(tr("Switch to computer…"))
            .show_ui(ui, |ui| {
                for (key, name, enabled) in &snapshot.targets {
                    if ui.add_enabled(*enabled, egui::Button::new(name)).clicked() {
                        send(Action::Quick(Command::Target(*key)));
                    }
                }
            });
    }
    let switch_label = tr(if snapshot.targets.is_empty() {
        "Switch to the other PC"
    } else {
        "Switch to next computer"
    });
    let switch = ui.add_enabled(
        snapshot.can_switch,
        primary_button(ui, &switch_label).min_size(Vec2::new(ui.available_width(), 34.0)),
    );
    if switch.clicked() {
        send(if snapshot.monitor {
            Action::MonitorSwitch
        } else {
            Action::Switch
        });
    }
    let edge_pause = if snapshot.edge_available {
        let mut paused = snapshot.edge_paused;
        let response = ui
            .add_enabled(
                snapshot.can_edit,
                egui::Checkbox::new(&mut paused, tr("Pause edge switching")),
            )
            .on_hover_text(tr("Until you resume or switch computers"));
        if response.changed() {
            send(Action::Quick(Command::EdgePause(paused)));
        }
        Some(response)
    } else {
        None
    };
    ui.separator();
    egui::Grid::new("quick-device-toggles")
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (index, (device, label, value, enabled)) in [
                (Device::Audio, "Sound", snapshot.audio, true),
                (Device::Microphone, "Microphone", snapshot.microphone, true),
                (
                    Device::Keyboard,
                    "Keyboard",
                    snapshot.keyboard,
                    !snapshot.keyboard || snapshot.can_disable_keyboard,
                ),
                (
                    Device::Mouse,
                    "Mouse",
                    snapshot.mouse,
                    !snapshot.mouse || snapshot.can_disable_mouse,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let mut value = value;
                let icon = match device {
                    Device::Audio => super::view::DeviceIcon::Headphones,
                    Device::Microphone => super::view::DeviceIcon::Microphone,
                    Device::Keyboard => super::view::DeviceIcon::Keyboard,
                    Device::Mouse => super::view::DeviceIcon::Mouse,
                };
                if super::view::device_checkbox(
                    ui,
                    icon,
                    &mut value,
                    label,
                    snapshot.visual.devices[icon.index()].as_ref(),
                    enabled && snapshot.can_edit,
                )
                .on_disabled_hover_text(if snapshot.can_edit {
                    format!(
                        "{} (F11)",
                        tr("Return control before changing shared input devices.")
                    )
                } else {
                    tr("Connect another saved computer to change shared settings.")
                })
                .changed()
                {
                    send(Action::Quick(Command::Toggle(device, value)));
                }
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    if let Some(mut paused) = snapshot.local_sharing_pause
        && ui
            .checkbox(
                &mut paused,
                tr("Pause microphone and clipboard on this computer"),
            )
            .changed()
    {
        send(Action::Quick(Command::LocalSharingPause(paused)));
    }
    if !snapshot.output.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(&snapshot.output)
                    .small()
                    .color(ui.visuals().weak_text_color()),
            )
            .truncate(),
        )
        .on_hover_text(&snapshot.output);
    }
    ui.separator();
    for row in &snapshot.levels {
        let mut level = row.value;
        let changed = ui
            .horizontal(|ui| {
                if !snapshot.can_edit {
                    ui.disable();
                }
                let caption = tr(if row.system {
                    "System volume"
                } else {
                    "Relative volume"
                });
                ui.add_sized(
                    [100.0, 30.0],
                    egui::Label::new(
                        RichText::new(&row.name).color(
                            row.color
                                .map(|color| {
                                    super::view::contrast_color(color, ui.visuals().dark_mode)
                                })
                                .unwrap_or(ui.visuals().text_color()),
                        ),
                    )
                    .truncate(),
                )
                .on_hover_text(format!("{} · {}", row.name, caption));
                let slider = ui
                    .scope(|ui| {
                        let mute_width = ui
                            .painter()
                            .layout_no_wrap(
                                tr("Mute"),
                                egui::TextStyle::Body.resolve(ui.style()),
                                ui.visuals().text_color(),
                            )
                            .size()
                            .x
                            + ui.spacing().icon_width
                            + ui.spacing().icon_spacing;
                        ui.spacing_mut().slider_width =
                            (ui.available_width() - mute_width - 88.0).clamp(48.0, 180.0);
                        ui.add(egui::Slider::new(&mut level.volume, 0..=100).suffix(" %"))
                    })
                    .inner
                    .changed();
                ui.checkbox(&mut level.muted, tr("Mute")).changed() || slider
            })
            .inner;
        if changed {
            send(Action::Quick(if let Some(key) = row.group_key {
                Command::GroupLevel { key, level }
            } else {
                Command::Level {
                    remote: row.remote,
                    level,
                }
            }));
        }
    }
    if !snapshot.notice.is_empty() {
        ui.add(
            egui::Label::new(
                RichText::new(tr(&snapshot.notice)).color(ui.visuals().error_fg_color),
            )
            .truncate(),
        )
        .on_hover_text(tr(&snapshot.notice));
    }
    (switch, edge_pause)
}

fn footer_actions(
    ui: &mut egui::Ui,
    bounds: egui::Rect,
    send: &mut impl FnMut(Action),
) -> [egui::Rect; 2] {
    let middle = bounds.center().x;
    let gap = ui.spacing().item_spacing.x * 0.5;
    let mut left = bounds;
    left.max.x = middle - gap;
    let mut right = bounds;
    right.min.x = middle + gap;
    [
        (left, "Open Desk Switch", Action::OpenFromTray),
        (right, "Quit application", Action::Quit),
    ]
    .map(|(rect, label, action)| {
        let label = crate::i18n::tr(label);
        let button = ui
            .place(rect, egui::Button::new(&label).truncate())
            .on_hover_text(label);
        if button.clicked() {
            send(action);
        }
        button.rect
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_controls_header_starts_a_native_move() {
        let ctx = egui::Context::default();
        let input = |events| egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, preferred_size())),
            events,
            ..Default::default()
        };
        let render = |ui: &mut egui::Ui| {
            content(ui, &Snapshot::default(), |_| {});
        };
        let start = egui::pos2(72.0, 27.0);
        let _ = ctx.run_ui(input(Vec::new()), render);
        let pressed = ctx.run_ui(
            input(vec![
                egui::Event::PointerMoved(start),
                egui::Event::PointerButton {
                    pos: start,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ]),
            render,
        );
        let result = ctx.run_ui(
            input(vec![egui::Event::PointerMoved(
                start + egui::vec2(36.0, 2.0),
            )]),
            render,
        );
        assert!([pressed, result].iter().any(|frame| {
            frame.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::StartDrag)
        }));
    }

    #[test]
    fn each_closed_popup_gets_its_own_tray_splash() {
        let ctx = egui::Context::default();
        let (send, _) = std::sync::mpsc::channel();
        let popup = Popup::new(send);
        let allowed = Splash::new().is_some();

        popup.open(&ctx, 0, 0, false);
        assert!(popup.state.lock().unwrap().splash.is_none());
        popup.close(&ctx);

        popup.open(&ctx, 0, 0, true);
        assert_eq!(popup.state.lock().unwrap().splash.is_some(), allowed);
        popup.open(&ctx, 0, 0, true);
        let state = popup.state.lock().unwrap();
        assert!(!state.open);
        assert!(state.splash.is_none());
    }

    #[test]
    fn popup_pause_can_be_resumed_and_does_not_disable_manual_switching() {
        for (paused, control, expected) in [
            (false, 1, Action::Quick(Command::EdgePause(true))),
            (true, 1, Action::Quick(Command::EdgePause(false))),
            (true, 0, Action::Switch),
        ] {
            let ctx = egui::Context::default();
            let snapshot = Snapshot {
                can_switch: true,
                can_edit: true,
                edge_available: true,
                edge_paused: paused,
                targets: vec![([1; 32], "Another computer".into(), true)],
                ..Default::default()
            };
            let raw = || egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, preferred_size())),
                ..Default::default()
            };
            let mut rects = [egui::Rect::NOTHING; 2];
            for _ in 0..3 {
                let _ = ctx.run_ui(raw(), |ui| {
                    let (switch, pause) = body(ui, &snapshot, &mut |_| {});
                    rects = [switch.rect, pause.unwrap().rect];
                });
            }
            let mut actions = Vec::new();
            for pressed in [true, false] {
                let mut input = raw();
                input.events = vec![
                    egui::Event::PointerMoved(rects[control].center()),
                    egui::Event::PointerButton {
                        pos: rects[control].center(),
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ];
                let _ = ctx.run_ui(input, |ui| {
                    body(ui, &snapshot, &mut |action| actions.push(action));
                });
            }
            assert!(actions == [expected]);
        }
    }

    #[test]
    fn child_popup_open_close_and_quit_wake_the_hidden_main_dispatcher() {
        for action in [
            Action::Show,
            Action::OpenFromTray,
            Action::QuickClose,
            Action::Quit,
            Action::FileTransfers,
        ] {
            let ctx = egui::Context::default();
            ctx.set_embed_viewports(false);
            // Drain the root's initial repaint requests before entering a child.
            for _ in 0..8 {
                let _ = ctx.run_ui(egui::RawInput::default(), |_| {});
            }
            let repaints = Arc::new(Mutex::new(Vec::new()));
            let reported = repaints.clone();
            ctx.set_request_repaint_callback(move |info| {
                reported.lock().unwrap().push(info.viewport_id);
            });
            let (send, receive) = std::sync::mpsc::channel();
            let mut input = egui::RawInput {
                viewport_id: id(),
                ..Default::default()
            };
            input.viewports.insert(
                id(),
                egui::ViewportInfo {
                    parent: Some(egui::ViewportId::ROOT),
                    ..Default::default()
                },
            );
            let output = ctx.run_ui(input, |ui| {
                assert_eq!(ui.ctx().viewport_id(), id());
                repaints.lock().unwrap().clear();
                super::super::tray::dispatch(&send, ui.ctx(), action);
            });
            assert!(
                receive
                    .recv_timeout(std::time::Duration::from_secs(1))
                    .unwrap()
                    == action
            );
            assert!(
                repaints.lock().unwrap().contains(&egui::ViewportId::ROOT),
                "the hidden root must be awakened from the child viewport"
            );
            if action == Action::Show {
                let root = &output.viewport_output[&egui::ViewportId::ROOT];
                assert!(
                    root.commands
                        .contains(&egui::ViewportCommand::Visible(true))
                );
                assert!(root.commands.contains(&egui::ViewportCommand::Focus));
            }
        }
    }

    #[test]
    fn popup_stays_within_the_work_area_on_negative_and_positive_monitors() {
        for bounds in [
            egui::Rect::from_min_size(egui::pos2(-1920.0, 0.0), egui::vec2(1920.0, 1040.0)),
            egui::Rect::from_min_size(egui::pos2(0.0, -1080.0), egui::vec2(1920.0, 1080.0)),
            egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(640.0, 480.0)),
            egui::Rect::from_min_size(egui::pos2(-320.0, -240.0), egui::vec2(320.0, 240.0)),
        ] {
            for anchor in [bounds.left_top(), bounds.right_bottom(), bounds.center()] {
                let popup = fitted(anchor, bounds);
                assert!(bounds.contains_rect(popup));
                assert!(popup.width() <= WIDTH && popup.height() <= HEIGHT);
                if bounds.height() < HEIGHT {
                    assert!(popup.height() < HEIGHT);
                } else {
                    assert_eq!(popup.size(), preferred_size());
                }
            }
        }
    }

    #[test]
    fn footer_actions_stay_visible_and_clickable_when_popup_content_overflows() {
        let snapshot = Snapshot {
            visual: super::super::view::WorkspaceVisual::from_workspace(
                &crate::group::model::tests::fixture(4),
            ),
            connected: true,
            can_switch: true,
            peer: "32 computers connected".into(),
            output: "USB Headphones".into(),
            target: "Computer 1".into(),
            targets: vec![([1; 32], "Computer 1".into(), true)],
            levels: (0..32)
                .map(|index| Level {
                    group_key: Some([index + 1; 32]),
                    name: format!("Computer {index}"),
                    remote: true,
                    system: false,
                    value: AudioLevel::default(),
                    color: None,
                })
                .collect(),
            notice: "The selected monitor is unavailable".into(),
            transfers: 3,
            ..Default::default()
        };
        for work_area in [
            egui::vec2(640.0, 480.0),
            egui::vec2(320.0, 240.0),
            egui::vec2(1920.0, 1080.0),
        ] {
            let ctx = egui::Context::default();
            super::super::view::style(&ctx, "dark");
            let size = fitted(Pos2::ZERO, egui::Rect::from_min_size(Pos2::ZERO, work_area)).size();
            let bounds = egui::Rect::from_min_size(Pos2::ZERO, size);
            let input = || egui::RawInput {
                screen_rect: Some(bounds),
                ..Default::default()
            };
            let mut buttons = [egui::Rect::NOTHING; 2];
            for _ in 0..3 {
                let _ = ctx.run_ui(input(), |ui| buttons = content(ui, &snapshot, |_| {}));
            }
            for (button, action) in buttons
                .into_iter()
                .zip([Action::OpenFromTray, Action::Quit])
            {
                assert!(
                    bounds.contains_rect(button),
                    "footer outside {bounds:?}: {button:?}"
                );
                assert!(button.is_positive());
                let mut actions = Vec::new();
                for pressed in [true, false] {
                    let mut input = input();
                    input.events = vec![
                        egui::Event::PointerMoved(button.center()),
                        egui::Event::PointerButton {
                            pos: button.center(),
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ];
                    let _ = ctx.run_ui(input, |ui| {
                        content(ui, &snapshot, |action| actions.push(action));
                    });
                }
                assert!(
                    actions == [action],
                    "visible footer button did not dispatch its action"
                );
            }
        }
    }
}
