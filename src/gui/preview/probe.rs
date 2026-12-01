//! Exercises the native preview lifecycle and reports settle, CPU, and repaint measurements.

use crate::gui::Action;
use anyhow::Result;
use eframe::egui;
use std::path::PathBuf;

pub(super) fn viewport_probe(
    ctx: egui::Context,
    send: std::sync::mpsc::Sender<Action>,
    output: PathBuf,
) -> Result<()> {
    anyhow::ensure!(
        output.is_absolute(),
        "viewport probe needs an absolute output path"
    );
    std::fs::create_dir_all(&output)?;
    std::thread::Builder::new()
        .name("Desk Switch bounded viewport probe".into())
        .spawn(move || {
            use std::time::Duration;
            std::thread::sleep(Duration::from_secs(2));
            for (name, action, popup) in [
                ("both-visible", Action::QuickOpen { x: 1200, y: 400 }, true),
                ("main-hidden", Action::Hide, true),
                ("restored", Action::OpenFromTray, false),
                ("both-again", Action::QuickOpen { x: 1200, y: 400 }, true),
                ("popup-closed", Action::QuickClose, false),
                ("hidden", Action::Hide, false),
                ("restored-again", Action::OpenFromTray, false),
            ] {
                crate::gui::tray::dispatch(&send, &ctx, action);
                std::thread::sleep(Duration::from_secs(2));
                for (id, suffix) in [
                    (egui::ViewportId::ROOT, "main"),
                    (crate::gui::popup::id(), "popup"),
                ] {
                    if (id == egui::ViewportId::ROOT && name != "main-hidden" && name != "hidden")
                        || (id == crate::gui::popup::id() && popup)
                    {
                        ctx.send_viewport_cmd_to(
                            id,
                            egui::ViewportCommand::Screenshot(egui::UserData::new(format!(
                                "{name}-{suffix}"
                            ))),
                        );
                        ctx.request_repaint_of(id);
                    }
                }
            }
            std::thread::sleep(Duration::from_secs(1));
            crate::gui::tray::dispatch(&send, &ctx, Action::Quit);
        })?;
    Ok(())
}

pub(super) fn render_probe(
    ctx: egui::Context,
    frames: std::sync::Arc<std::sync::atomic::AtomicU64>,
    backend: String,
    causes: std::sync::Arc<std::sync::Mutex<std::collections::BTreeMap<String, u64>>>,
    output: PathBuf,
    send: std::sync::mpsc::Sender<Action>,
    file_progress: bool,
) -> Result<()> {
    anyhow::ensure!(
        output.is_absolute(),
        "render probe needs an absolute output path"
    );
    std::thread::Builder::new()
        .name("Desk Switch bounded render probe".into())
        .spawn(move || {
            use std::{
                sync::atomic::Ordering,
                time::{Duration, Instant},
            };
            let mut samples = Vec::new();
            let states: &[&str] = if file_progress { &["visible-idle", "minimized", "hidden", "restored-idle"] } else { &["visible-idle", "switched-idle", "popup-idle", "main-hidden-popup-idle", "hidden", "restored-idle"] };
            let frame_count = || frames.load(Ordering::Relaxed) + crate::gui::popup::FRAMES.load(Ordering::Relaxed) + crate::gui::file_progress::FRAMES.load(Ordering::Relaxed);
            for &state in states {
                let transition_start = frame_count();
                if file_progress {
                    let progress = crate::gui::file_progress::id();
                    if state == "hidden" {
                        ctx.send_viewport_cmd_to(progress, egui::ViewportCommand::Minimized(false));
                        ctx.send_viewport_cmd_to(progress, egui::ViewportCommand::Visible(false));
                    } else {
                        ctx.send_viewport_cmd_to(progress, egui::ViewportCommand::Visible(true));
                        ctx.send_viewport_cmd_to(progress, egui::ViewportCommand::Minimized(state == "minimized"));
                    }
                } else {
                    let action = match state {
                        "switched-idle" => Some(Action::Quick(crate::gui::popup::Command::Target([0x33; 32]))),
                        "popup-idle" => Some(Action::QuickOpen { x: 1200, y: 400 }),
                        "main-hidden-popup-idle" => Some(Action::Hide),
                        "hidden" => Some(Action::QuickClose),
                        "restored-idle" => Some(Action::OpenFromTray),
                        _ => None,
                    };
                    if let Some(action) = action { crate::gui::tray::dispatch(&send, &ctx, action); }
                }
                // Resize, font uploads and finite scroll-bar animations can outlive
                // the first frame. Measure only after two seconds without UI work.
                let warm = Instant::now();
                let mut quiet = Instant::now();
                let mut previous = frame_count();
                while warm.elapsed() < Duration::from_secs(if file_progress { 6 } else { 5 })
                    && quiet.elapsed() < Duration::from_secs(2)
                {
                    std::thread::sleep(Duration::from_millis(100));
                    let current = frame_count();
                    if current != previous {
                        previous = current;
                        quiet = Instant::now();
                    }
                }
                let settled = quiet.elapsed() >= Duration::from_secs(2);
                let transition_frames = frame_count() - transition_start;
                let start = frames.load(Ordering::Relaxed);
                let popup_start = crate::gui::popup::FRAMES.load(Ordering::Relaxed);
                let progress_start = crate::gui::file_progress::FRAMES.load(Ordering::Relaxed);
                let input_start: u64 = causes.lock().unwrap().iter().filter(|(key, _)| key.starts_with("input:")).map(|(_, count)| count).sum();
                #[cfg(any(windows, target_os = "linux"))]
                let activity = crate::gui::software::activity();
                let cpu_start = cpu_seconds();
                let since = Instant::now();
                // Keep the six-state workspace proof bounded to one minute,
                // including its settling budget. Progress has only four states.
                std::thread::sleep(Duration::from_secs(if file_progress { 6 } else { 5 }));
                #[cfg(any(windows, target_os = "linux"))]
                let activity_delta = Some(std::array::from_fn::<_, 2, _>(|i| crate::gui::software::activity()[i] - activity[i]));
                #[cfg(target_os = "macos")]
                let activity_delta: Option<[u64; 2]> = None;
                samples.push(serde_json::json!({
                    "state": state, "seconds": since.elapsed().as_secs_f64(),
                    "settled": settled, "transition_ui_frames": transition_frames, "warm_seconds": warm.elapsed().as_secs_f64() - since.elapsed().as_secs_f64(),
                    "ui_frames": frames.load(Ordering::Relaxed) - start,
                    "popup_ui_frames": crate::gui::popup::FRAMES.load(Ordering::Relaxed) - popup_start,
                    "file_progress_ui_frames": crate::gui::file_progress::FRAMES.load(Ordering::Relaxed) - progress_start,
                    "file_progress_minimized": file_progress.then(|| ctx.input(|input| input.raw.viewports.get(&crate::gui::file_progress::id()).and_then(|viewport| viewport.minimized))),
                    "input_events": causes.lock().unwrap().iter().filter(|(key, _)| key.starts_with("input:")).map(|(_, count)| count).sum::<u64>() - input_start,
                    "rasterized_and_presented": activity_delta,
                    "cpu_one_core_percent": cpu_start.zip(cpu_seconds()).map(|(a,b)| (b-a)*100.0/since.elapsed().as_secs_f64()),
                }));
            }
            let result = serde_json::to_string_pretty(&serde_json::json!({
                "backend": backend, "fixture": true, "main_offscreen": true, "samples": samples,
                "file_progress_viewport": file_progress,
                "total_ui_frames": frames.load(Ordering::Relaxed),
                "repaint_causes": *causes.lock().unwrap(),
            }))
            .map_err(anyhow::Error::from)
            .and_then(|data| crate::config::write_atomic(&output, &data));
            if let Err(error) = result {
                eprintln!("Render probe failed: {error:#}");
            }
            crate::gui::tray::dispatch(&send, &ctx, Action::Quit);
        })?;
    Ok(())
}

#[cfg(windows)]
fn cpu_seconds() -> Option<f64> {
    use windows_sys::Win32::{
        Foundation::FILETIME,
        System::Threading::{GetCurrentProcess, GetProcessTimes},
    };
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exited = created;
    let mut kernel = created;
    let mut user = created;
    // SAFETY: the pseudo-handle belongs to this process and all output pointers
    // reference initialized, writable FILETIME values for the duration of the call.
    let ok = unsafe {
        GetProcessTimes(
            GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    let ticks =
        |time: FILETIME| (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime);
    (ok != 0).then(|| (ticks(kernel) + ticks(user)) as f64 / 10_000_000.0)
}
#[cfg(target_os = "linux")]
fn cpu_seconds() -> Option<f64> {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: the process CPU clock only writes the live, initialized timespec
    // and does not inspect or change any device or power-management state.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) };
    (ok == 0).then(|| time.tv_sec as f64 + time.tv_nsec as f64 / 1_000_000_000.0)
}
#[cfg(target_os = "macos")]
fn cpu_seconds() -> Option<f64> {
    None
}
