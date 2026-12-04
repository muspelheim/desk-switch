//! Connects the desktop presentation model to the platform window host.

use super::{
    Desktop,
    model::Preferences,
    runtime::LaunchMode,
    splash::{Frame, Splash},
    tray,
};
#[cfg(any(windows, target_os = "linux"))]
use super::{geometry::WindowLayout, software};
use crate::config;
use anyhow::{Context, Result};
use eframe::egui;
use std::path::PathBuf;

#[cfg(all(test, debug_assertions))]
mod tests;
#[cfg(windows)]
mod windows_activation;

pub fn run(start_hidden: bool) -> Result<()> {
    run_at(start_hidden, config::state_dir()?)
}

const ALREADY_OPEN: &str = "Desk Switch уже открыт для этого профиля";
pub(super) const WORKSPACE_START_SIZE: [f32; 2] = [1000.0, 700.0];
pub(super) const WORKSPACE_MIN_SIZE: [f32; 2] = [720.0, 500.0];

pub fn run_at(start_hidden: bool, dir: PathBuf) -> Result<()> {
    anyhow::ensure!(dir.is_absolute(), "путь профиля должен быть абсолютным");
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir)?;
    let _lock = match config::lock(&dir, "desktop.lock") {
        Ok(lock) => lock,
        Err(error) => {
            #[cfg(windows)]
            {
                if windows_activation::notify_existing(&dir, !start_hidden) {
                    return Ok(());
                }
                show_already_open_notice(&dir);
            }
            return Err(error).context(ALREADY_OPEN);
        }
    };
    #[cfg(windows)]
    let activation_event = windows_activation::create_event(&dir).ok();
    config::apply_workspace_reset(&dir, || {
        let mut prefs = Preferences::load(&dir)?;
        prefs.workspace = Default::default();
        prefs.save(&dir)
    })?;
    crate::diagnostics_log::enable_if_requested(&dir);
    let icon = egui::IconData {
        rgba: tray::icon_rgba(64),
        width: 64,
        height: 64,
    };
    let size = workspace_start_size();
    let minimum = WORKSPACE_MIN_SIZE;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Desk Switch")
            .with_app_id("com.deskswitch.Desktop")
            .with_visible(!start_hidden)
            .with_active(!start_hidden)
            .with_inner_size(size)
            .with_min_inner_size([minimum[0].min(size[0]), minimum[1].min(size[1])])
            .with_icon(icon),
        ..Default::default()
    };
    #[cfg(any(windows, target_os = "linux"))]
    return software::run_with_layout(options.viewport, WindowLayout::load(&dir), move |cc| {
        let desktop = HostedDesktop::new(cc.egui_ctx.clone(), dir, start_hidden);
        #[cfg(windows)]
        let desktop = desktop.listen_for_activation(&cc.egui_ctx, activation_event);
        Ok(Box::new(desktop))
    })
    .map_err(anyhow::Error::msg);
    #[cfg(target_os = "macos")]
    eframe::run_native(
        "Desk Switch",
        options,
        Box::new(move |cc| {
            Ok(Box::new(HostedDesktop::new(
                cc.egui_ctx.clone(),
                dir,
                start_hidden,
            )))
        }),
    )
    .map_err(|error| anyhow::anyhow!("открытие окна Desk Switch: {error}"))
}

fn workspace_start_size() -> [f32; 2] {
    #[cfg(windows)]
    // SAFETY: monitor queries read the primary display's geometry and populate
    // local, initialized structures. They don't move or activate any window.
    unsafe {
        use windows_sys::Win32::{
            Foundation::POINT,
            Graphics::Gdi::{
                GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
            },
            UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        };
        let monitor = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let (mut dpi_x, mut dpi_y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
            let area = info.rcWork;
            let width = (area.right - area.left) as f32 * 96.0 / dpi_x.max(96) as f32;
            let height = (area.bottom - area.top) as f32 * 96.0 / dpi_y.max(96) as f32;
            // Leave room for window borders/title and the desktop's default placement.
            return fit_workspace([width, height]);
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(screen) =
        objc2::MainThreadMarker::new().and_then(objc2_app_kit::NSScreen::mainScreen)
    {
        let area = screen.visibleFrame();
        return fit_workspace([area.size.width as f32, area.size.height as f32]);
    }
    WORKSPACE_START_SIZE
}

#[cfg(any(windows, target_os = "macos"))]
fn fit_workspace([width, height]: [f32; 2]) -> [f32; 2] {
    [
        WORKSPACE_START_SIZE[0].min((width - 24.0).max(1.0)),
        WORKSPACE_START_SIZE[1].min((height - 52.0).max(1.0)),
    ]
}

#[cfg(windows)]
fn show_already_open_notice(dir: &std::path::Path) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};

    let language = Preferences::load(dir).unwrap_or_default().language;
    let message = crate::i18n::tr_language(&language, ALREADY_OPEN)
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    let title = "Desk Switch"
        .encode_utf16()
        .chain(Some(0))
        .collect::<Vec<_>>();
    // SAFETY: the message and title are NUL-terminated UTF-16 buffers that
    // outlive the call, and the window handle may be null.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_ICONINFORMATION | MB_OK,
        );
    }
}

pub(super) struct HostedDesktop {
    #[cfg(windows)]
    activation: Option<windows_activation::Listener>,
    pub(super) desktop: Desktop,
    splash: Option<Splash>,
}

impl HostedDesktop {
    fn new(ctx: egui::Context, dir: PathBuf, start_hidden: bool) -> Self {
        let mode = if start_hidden {
            LaunchMode::Tray
        } else {
            LaunchMode::Window
        };
        let desktop = Desktop::new(ctx.clone(), dir, mode);
        Self::with_desktop(desktop, !start_hidden)
    }

    pub(super) fn with_desktop(desktop: Desktop, play_splash: bool) -> Self {
        let splash =
            (play_splash && desktop.prefs.show_splash_on_launch && !desktop.prefs.reduced_motion)
                .then(Splash::new)
                .flatten();
        Self {
            #[cfg(windows)]
            activation: None,
            desktop,
            splash,
        }
    }

    #[cfg(windows)]
    fn listen_for_activation(
        mut self,
        ctx: &egui::Context,
        event: Option<std::os::windows::io::OwnedHandle>,
    ) -> Self {
        let send = self.desktop.quick.sender();
        let ctx = ctx.clone();
        self.activation = event.and_then(|event| {
            windows_activation::Listener::start(event, move || {
                tray::dispatch(&send, &ctx, super::Action::Show);
            })
            .ok()
        });
        self
    }

    #[cfg(debug_assertions)]
    pub(super) fn paint_fixed_splash(
        &mut self,
        ui: &mut egui::Ui,
        time: f32,
        workspace: impl FnOnce(&mut Desktop, &mut egui::Ui),
    ) {
        self.paint_at(ui, Frame::at(time * 1000.0), workspace);
    }

    fn update_splash(&mut self, ctx: &egui::Context) {
        if self.desktop.hidden || self.desktop.quitting {
            self.splash = None;
            self.desktop.tray_splash_pending = false;
        } else if ctx.input(|input| input.viewport().minimized == Some(true)) {
            self.splash = None;
        } else if std::mem::take(&mut self.desktop.tray_splash_pending)
            && self.desktop.prefs.show_splash_from_tray
            && !self.desktop.prefs.reduced_motion
        {
            self.splash = Splash::new();
        }
    }

    fn paint(&mut self, ui: &mut egui::Ui, workspace: impl FnOnce(&mut Desktop, &mut egui::Ui)) {
        let frame = self
            .splash
            .as_mut()
            .and_then(|splash| splash.next(ui.ctx()));
        if let Some(frame) = frame {
            self.paint_at(ui, frame, workspace);
        } else {
            self.splash = None;
            workspace(&mut self.desktop, ui);
        }
    }

    fn paint_at(
        &mut self,
        ui: &mut egui::Ui,
        frame: Frame,
        workspace: impl FnOnce(&mut Desktop, &mut egui::Ui),
    ) {
        let Some(splash) = &self.splash else {
            workspace(&mut self.desktop, ui);
            return;
        };
        // The workspace stays unbuilt behind the scene until just before the iris opens onto it.
        if frame.builds_workspace() {
            workspace(&mut self.desktop, ui);
        }
        splash.paint(ui, frame);
    }
}

#[cfg(any(target_os = "macos", debug_assertions))]
impl eframe::App for HostedDesktop {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.desktop, ctx, frame);
        self.update_splash(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.paint(ui, |desktop, ui| eframe::App::ui(desktop, ui, frame));
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl software::App for HostedDesktop {
    fn logic(&mut self, ctx: &egui::Context) {
        software::App::logic(&mut self.desktop, ctx);
        self.update_splash(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui) {
        self.paint(ui, software::App::ui);
    }

    fn frame_presented(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        at: std::time::Instant,
    ) {
        if viewport == egui::ViewportId::ROOT {
            if let Some(splash) = &mut self.splash {
                splash.start_after_present(ctx, viewport, at);
            }
        } else if viewport == super::popup::id() {
            self.desktop.quick.frame_presented(ctx, at);
        }
    }

    fn geometry_ready(&self, viewport: egui::ViewportId) -> bool {
        viewport != egui::ViewportId::ROOT || self.splash.is_none()
    }
}

impl eframe::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.tick(ctx);
        self.quick_popup(ctx);
        self.transfer_progress(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        // Eframe can invoke the parent UI while a deferred child is visible.
        // Keep its dispatcher alive without rebuilding a hidden workspace or
        // scheduling that workspace's next animation frame.
        if self.hidden
            || ui
                .ctx()
                .input(|input| input.viewport().minimized == Some(true))
        {
            return;
        }
        self.render(ui);
        self.paired_update_dialog(ui.ctx());
        self.cable_dialog(ui.ctx());
        self.presented = true;
    }
}

#[cfg(any(windows, target_os = "linux"))]
impl software::App for Desktop {
    fn logic(&mut self, ctx: &egui::Context) {
        self.tick(ctx);
        self.quick_popup(ctx);
        self.transfer_progress(ctx);
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        if self.hidden
            || ui
                .ctx()
                .input(|input| input.viewport().minimized == Some(true))
        {
            return;
        }
        self.render(ui);
        self.paired_update_dialog(ui.ctx());
        self.cable_dialog(ui.ctx());
        self.presented = true;
    }
}
