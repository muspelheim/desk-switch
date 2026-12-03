//! Developer-only native screenshots. No discovery, device probe or child service.
//! This module and CLI entry point are absent from release builds.
mod capture;
mod fixture;
mod probe;
mod sequence;

use self::{
    capture::Capture,
    probe::{render_probe, viewport_probe},
};
use super::{Desktop, host::HostedDesktop, runtime::LaunchMode, splash::Splash};
use crate::{lifecycle::InputStatus, workspace::Plan};
use anyhow::{Context, Result};
use eframe::egui;
use std::path::PathBuf;

#[cfg(feature = "android-remote")]
pub(super) const SHOW_PHONE_SETTINGS: &str = "preview-scroll-to-phone-settings";

pub(super) fn sync_input_status(state: &mut crate::group::model::Workspace) {
    let source = state.plan().input;
    let target = state
        .active_input
        .as_ref()
        .filter(|key| !state.switch_pending() && state.members[*key].compatible())
        .or(source.as_ref());
    for (key, member) in &mut state.members {
        member.node.input =
            (source.is_some() && member.compatible()).then_some(if target == Some(key) {
                InputStatus::Here
            } else {
                InputStatus::Peer
            });
    }
}

struct PreviewApp {
    desktop: HostedDesktop,
    fixed_splash: Option<f32>,
    #[cfg(windows)]
    offscreen: bool,
    frames: std::sync::Arc<std::sync::atomic::AtomicU64>,
    causes: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, u64>>>,
    capture: Option<Capture>,
    sequence: Option<sequence::Sequence>,
}

impl PreviewApp {
    fn tick_capture(&mut self, ctx: &egui::Context) {
        if let Some(capture) = &mut self.capture {
            capture.tick(ctx, &mut self.desktop.desktop);
        }
        if self
            .sequence
            .as_mut()
            .is_some_and(|record| record.tick(ctx))
        {
            self.desktop.desktop.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn request_sequence_frame(&mut self, ctx: &egui::Context) {
        if let Some(sequence) = &mut self.sequence {
            sequence.request(ctx);
        }
    }
}

impl eframe::App for PreviewApp {
    fn raw_input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        if std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some() {
            for event in &input.events {
                let name = match event {
                    egui::Event::PointerMoved(_) => Some("input:PointerMoved"),
                    egui::Event::PointerButton { .. } => Some("input:PointerButton"),
                    egui::Event::MouseWheel { .. } => Some("input:MouseWheel"),
                    egui::Event::Key { .. } => Some("input:Key"),
                    egui::Event::Text(_) => Some("input:Text"),
                    _ => None,
                };
                if let Some(name) = name {
                    *self.causes.lock().unwrap().entry(name.into()).or_default() += 1;
                }
            }
        }
        if let Some(directory) = std::env::var_os("DESK_SWITCH_VIEWPORT_PROBE") {
            for event in &input.events {
                if let egui::Event::Screenshot {
                    user_data, image, ..
                } = event
                    && let Some(name) = user_data
                        .data
                        .as_ref()
                        .and_then(|data| data.downcast_ref::<String>())
                {
                    let path = PathBuf::from(&directory).join(format!("{name}.png"));
                    image::save_buffer(
                        path,
                        image.as_raw(),
                        image.width() as u32,
                        image.height() as u32,
                        image::ColorType::Rgba8,
                    )
                    .unwrap();
                }
            }
        }
    }
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        eframe::App::logic(&mut self.desktop, ctx, frame);
        self.tick_capture(ctx);
    }
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        {
            let mut causes = self.causes.lock().unwrap();
            for cause in ui.ctx().repaint_causes() {
                *causes.entry(cause.to_string()).or_default() += 1;
            }
        }
        self.frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(time) = self.fixed_splash {
            self.desktop.paint_fixed_splash(ui, time, |desktop, ui| {
                eframe::App::ui(desktop, ui, frame);
            });
        } else {
            eframe::App::ui(&mut self.desktop, ui, frame);
        }
        self.request_sequence_frame(ui.ctx());
    }
}

pub fn run(case: &str, dir: PathBuf) -> Result<()> {
    if case.starts_with("shared-four-layout") {
        anyhow::ensure!(
            matches!(
                case,
                "shared-four-layout"
                    | "shared-four-layout-overlap"
                    | "shared-four-layout-offline"
                    | "shared-four-layout-unavailable"
                    | "shared-four-layout-stale"
                    | "shared-four-layout-unknown"
            ),
            "unknown display arrangement fixture"
        );
    }
    anyhow::ensure!(
        dir.is_absolute(),
        "preview needs an isolated absolute directory"
    );
    std::fs::create_dir_all(&dir)?;
    let _lock = crate::config::lock(&dir, "desktop.lock")?;
    let capture_path = std::env::var_os("DESK_SWITCH_CAPTURE_TO").map(PathBuf::from);
    if let Some(path) = &capture_path {
        anyhow::ensure!(path.is_absolute(), "capture output must be absolute");
    }
    let (capture_send, capture_result) = std::sync::mpsc::sync_channel(1);
    let capturing = capture_path.is_some();
    let play_splash = case == "shared-four-splash";
    let sequence_path = std::env::var_os("DESK_SWITCH_CAPTURE_SEQUENCE").map(PathBuf::from);
    if let Some(directory) = &sequence_path {
        anyhow::ensure!(
            play_splash && directory.is_absolute() && !capturing,
            "sequence capture needs the splash fixture and a new absolute output directory"
        );
        anyhow::ensure!(!directory.exists(), "sequence output already exists");
    }
    let recording = sequence_path.is_some();
    let (sequence_send, sequence_result) = std::sync::mpsc::sync_channel(1);
    let fixed_splash = if capturing && play_splash {
        let time = std::env::var("DESK_SWITCH_PREVIEW_SPLASH_TIME")
            .ok()
            .map(|value| value.parse::<f32>())
            .transpose()?
            .unwrap_or(0.80);
        anyhow::ensure!(
            Splash::valid_sample_time(time),
            "capture time must be inside the splash sequence"
        );
        Some(time)
    } else {
        None
    };
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Desk Switch")
            .with_active(
                !capturing && !recording && std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_none(),
            )
            .with_inner_size(if case.starts_with("shared-four-file-progress") {
                [
                    480.0,
                    if case.ends_with("multiple") {
                        600.0
                    } else {
                        370.0
                    },
                ]
            } else if case.ends_with("quick-controls") {
                let size = super::popup::preferred_size();
                [size.x, size.y]
            } else {
                super::host::WORKSPACE_START_SIZE
            })
            .with_min_inner_size(if case.starts_with("shared-four-file-progress") {
                [400.0, 240.0]
            } else if case.ends_with("quick-controls") {
                let size = super::popup::preferred_size();
                [size.x, size.y]
            } else {
                super::host::WORKSPACE_MIN_SIZE
            })
            .with_icon(egui::IconData {
                rgba: super::tray::icon_rgba(64),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    let offscreen =
        capturing || recording || std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some();
    if offscreen {
        options.viewport = options.viewport.with_position([-15_000.0, -15_000.0]);
    }
    if let Ok(size) = std::env::var("DESK_SWITCH_PREVIEW_SIZE") {
        let (width, height) = size
            .split_once('x')
            .context("preview size must be WIDTHxHEIGHT")?;
        let (width, height) = (width.parse::<f32>()?, height.parse::<f32>()?);
        anyhow::ensure!(
            (320.0..=2560.0).contains(&width) && (240.0..=1600.0).contains(&height),
            "preview size is out of bounds"
        );
        options.viewport = options.viewport.with_inner_size([width, height]);
    }
    let case = case.to_owned();
    run_native_preview(options, move |ctx, backend| {
        eprintln!("Desk Switch preview renderer: {backend}");
        let mode = if capturing || recording {
            LaunchMode::Capture
        } else {
            LaunchMode::Window
        };
        let mut app = Desktop::new(ctx.clone(), dir, mode);
        app.fixture(&case);
        if let Ok(language) = std::env::var("DESK_SWITCH_PREVIEW_LANGUAGE") {
            if !crate::i18n::LANGUAGES
                .iter()
                .any(|(code, _)| *code == language)
            {
                anyhow::bail!("Unknown preview language");
            }
            app.prefs.language = language;
            crate::i18n::set_language(&app.prefs.language);
        }
        if let Ok(theme) = std::env::var("DESK_SWITCH_PREVIEW_THEME") {
            anyhow::ensure!(
                ["system", "light", "dark"].contains(&theme.as_str()),
                "Unknown preview theme"
            );
            app.prefs.theme = theme;
            super::view::style(&ctx, &app.prefs.theme);
        }
        let frames = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let causes = std::sync::Arc::new(std::sync::Mutex::new(std::collections::BTreeMap::new()));
        if let Some(output) = std::env::var_os("DESK_SWITCH_VIEWPORT_PROBE") {
            viewport_probe(ctx.clone(), app.quick.sender(), output.into())?;
        }
        if let Some(output) = std::env::var_os("DESK_SWITCH_RENDER_PROBE") {
            render_probe(
                ctx.clone(),
                frames.clone(),
                backend,
                causes.clone(),
                output.into(),
                app.quick.sender(),
                case == "shared-four-file-progress-native",
            )?;
        }
        Ok(PreviewApp {
            desktop: HostedDesktop::with_desktop(&ctx, app, play_splash),
            fixed_splash,
            #[cfg(windows)]
            offscreen,
            frames,
            causes,
            capture: capture_path.map(|output| Capture::new(output, capture_send)),
            sequence: recording.then(|| sequence::Sequence::new(sequence_send)),
        })
    })?;
    if capturing {
        capture_result
            .recv_timeout(std::time::Duration::from_secs(1))?
            .map_err(anyhow::Error::msg)?;
    }
    if let Some(directory) = &sequence_path {
        let frames = sequence_result
            .recv_timeout(std::time::Duration::from_secs(1))?
            .map_err(anyhow::Error::msg)?;
        sequence::save(directory, frames)?;
    }
    Ok(())
}

#[cfg(any(windows, target_os = "linux"))]
fn run_native_preview(
    options: eframe::NativeOptions,
    create: impl FnOnce(egui::Context, String) -> Result<PreviewApp> + 'static,
) -> Result<()> {
    super::software::run(options.viewport, move |cc| {
        create(cc.egui_ctx.clone(), super::software::BACKEND.into())
            .map(|app| Box::new(app) as Box<dyn super::software::App>)
            .map_err(|error| error.to_string())
    })
    .map_err(anyhow::Error::msg)
}

#[cfg(target_os = "macos")]
fn run_native_preview(
    options: eframe::NativeOptions,
    create: impl FnOnce(egui::Context, String) -> Result<PreviewApp> + 'static,
) -> Result<()> {
    eframe::run_native(
        "Desk Switch",
        options,
        Box::new(move |cc| {
            use eframe::glow::HasContext;
            let backend = cc
                .gl
                .as_ref()
                // SAFETY: the glow context is owned by the renderer that created it and
                // stays alive for this frame.
                .map(|gl| unsafe {
                    format!(
                        "Glow / OpenGL: {} / {}",
                        gl.get_parameter_string(eframe::glow::RENDERER),
                        gl.get_parameter_string(eframe::glow::VERSION)
                    )
                })
                .unwrap_or_else(|| "Unknown renderer".into());
            create(cc.egui_ctx.clone(), backend)
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(Into::into)
        }),
    )
    .map_err(|error| anyhow::anyhow!(error.to_string()))
}

#[cfg(any(windows, target_os = "linux"))]
impl super::software::App for PreviewApp {
    #[cfg(windows)]
    fn observes_global_input(&self) -> bool {
        !self.offscreen
    }

    fn logic(&mut self, ctx: &egui::Context) {
        super::software::App::logic(&mut self.desktop, ctx);
        self.tick_capture(ctx);
    }
    fn ui(&mut self, ui: &mut egui::Ui) {
        for cause in ui.ctx().repaint_causes() {
            *self
                .causes
                .lock()
                .unwrap()
                .entry(cause.to_string())
                .or_default() += 1;
        }
        self.frames
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(time) = self.fixed_splash {
            self.desktop
                .paint_fixed_splash(ui, time, super::software::App::ui);
        } else {
            super::software::App::ui(&mut self.desktop, ui);
        }
        self.request_sequence_frame(ui.ctx());
    }
    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        eframe::App::raw_input_hook(self, ctx, input);
    }

    fn frame_presented(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        at: std::time::Instant,
    ) {
        super::software::App::frame_presented(&mut self.desktop, ctx, viewport, at);
    }
}

impl Desktop {
    pub(super) fn preview_tick(&mut self, ctx: &egui::Context) {
        for _ in 0..32 {
            let Ok(action) = self.actions.try_recv() else {
                break;
            };
            self.action(action, ctx);
        }
        if let Some(local) = &mut self.preview {
            local.shared = self.prefs.workspace.shared.clone();
            if let Some(remote) = &mut self.pair.remote {
                remote.shared = local.shared.clone();
                self.pair.plan = Some(Plan::build(local, remote));
            }
        }
        let snapshot = self.tray_state();
        if self.tray_snapshot != snapshot {
            if let Some(tray) = &mut self.tray {
                tray.update(snapshot);
            }
            self.tray_snapshot = snapshot;
        }
        if ctx.input(|input| input.viewport().close_requested()) && !self.quitting {
            self.close_window(ctx);
        }
        if self.quitting {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        // Let fonts/layout settle for bounded capture, then sleep until input.
        if ctx.cumulative_pass_nr() < 2 {
            ctx.request_repaint();
        }
    }
}
