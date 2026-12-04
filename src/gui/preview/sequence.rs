//! Collects timestamped native frames in memory and saves them after the preview exits.

use anyhow::Result;
use eframe::egui;
use std::{
    path::Path,
    sync::{Arc, mpsc::SyncSender},
    time::{Duration, Instant},
};

const SAMPLE_INTERVAL: Duration = Duration::from_millis(32);
// Leave time after the 1.75 s intro for the workspace to register in the recording.
const FINISH: Duration = Duration::from_millis(2080);

pub(super) type Frames = Vec<(u64, Arc<egui::ColorImage>)>;
pub(super) type Completion = Result<Frames, &'static str>;

pub(super) struct Sequence {
    created: Instant,
    started: Option<Instant>,
    last_request: Option<Instant>,
    frames: Frames,
    result: Option<SyncSender<Completion>>,
}

impl Sequence {
    pub(super) fn new(result: SyncSender<Completion>) -> Self {
        Self {
            created: Instant::now(),
            started: None,
            last_request: None,
            frames: Vec::new(),
            result: Some(result),
        }
    }

    pub(super) fn request(&mut self, ctx: &egui::Context) {
        if self.result.is_none() {
            return;
        }
        let now = Instant::now();
        let start = *self.started.get_or_insert(now);
        let elapsed = now.duration_since(start);
        if elapsed < FINISH
            && self
                .last_request
                .is_none_or(|last| now.duration_since(last) >= SAMPLE_INTERVAL)
        {
            self.last_request = Some(now);
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::new(
                elapsed.as_micros() as u64,
            )));
        }
    }

    pub(super) fn tick(&mut self, ctx: &egui::Context) -> bool {
        if self.result.is_none() {
            return false;
        }
        ctx.input(|input| {
            for event in &input.raw.events {
                if let egui::Event::Screenshot {
                    user_data, image, ..
                } = event
                    && let Some(time) = user_data
                        .data
                        .as_ref()
                        .and_then(|data| data.downcast_ref::<u64>())
                {
                    self.frames.push((*time, image.clone()));
                }
            }
        });
        if self.started.is_some_and(|start| start.elapsed() >= FINISH)
            || self.created.elapsed() >= Duration::from_secs(5)
        {
            let frames = std::mem::take(&mut self.frames);
            let outcome = if frames.len() >= 3 {
                Ok(frames)
            } else {
                Err("Native renderer did not return a splash frame sequence")
            };
            let _ = self.result.take().unwrap().send(outcome);
            return true;
        }
        ctx.request_repaint_after(SAMPLE_INTERVAL);
        false
    }
}

pub(super) fn save(directory: &Path, frames: Frames) -> Result<()> {
    std::fs::create_dir(directory)?;
    let mut timeline = Vec::with_capacity(frames.len());
    for (index, (time_us, frame)) in frames.into_iter().enumerate() {
        let file = format!("frame-{index:03}.png");
        image::save_buffer(
            directory.join(&file),
            frame.as_raw(),
            frame.width() as u32,
            frame.height() as u32,
            image::ColorType::Rgba8,
        )?;
        timeline.push(serde_json::json!({ "file": file, "time_us": time_us }));
    }
    std::fs::write(
        directory.join("frames.json"),
        serde_json::to_vec_pretty(&timeline)?,
    )?;
    Ok(())
}
