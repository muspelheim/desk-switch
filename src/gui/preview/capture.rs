//! Saves a native framebuffer and exits after a bounded screenshot request.

use crate::gui::Desktop;
use eframe::egui;
use std::path::PathBuf;

pub(super) struct Capture {
    output: PathBuf,
    since: std::time::Instant,
    frames: u32,
    requested: bool,
    result: Option<std::sync::mpsc::SyncSender<Result<(), String>>>,
}
impl Capture {
    pub(super) fn new(
        output: PathBuf,
        result: std::sync::mpsc::SyncSender<Result<(), String>>,
    ) -> Self {
        Self {
            output,
            since: std::time::Instant::now(),
            frames: 0,
            requested: false,
            result: Some(result),
        }
    }

    pub(super) fn tick(&mut self, ctx: &egui::Context, desktop: &mut Desktop) {
        if self.result.is_none() {
            return;
        }
        self.frames += 1;
        let screenshot = ctx.input(|input| {
            input.raw.events.iter().find_map(|event| match event {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let outcome = if let Some(image) = screenshot {
            let temporary = self.output.with_extension("capture.png");
            Some(
                image::save_buffer(
                    &temporary,
                    image.as_raw(),
                    image.width() as u32,
                    image.height() as u32,
                    image::ColorType::Rgba8,
                )
                .map_err(anyhow::Error::from)
                .and_then(|()| std::fs::rename(temporary, &self.output).map_err(Into::into))
                .map_err(|error| error.to_string()),
            )
        } else if self.since.elapsed() > std::time::Duration::from_secs(10) || self.frames > 120 {
            Some(Err(
                "Native screenshot did not finish within its deadline".into()
            ))
        } else {
            None
        };
        if let Some(outcome) = outcome {
            let _ = self.result.take().unwrap().send(outcome);
            desktop.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if self.frames >= 4
            && self.since.elapsed() >= std::time::Duration::from_millis(250)
            && !self.requested
        {
            self.requested = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
            ctx.request_repaint();
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }
}
