//! Runs and paints the finite, foreground-only desktop launch animation.

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, TextureHandle, Vec2};
use std::time::{Duration, Instant};

mod artwork;

// Keep a short beat for the receiving display to respond before revealing the workspace.
const REVEAL_AT: f32 = 1.07;
const FINISH_AT: f32 = 1.45;
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);

pub(super) struct Splash {
    started: Option<Instant>,
    artwork: TextureHandle,
    tagline: String,
}

impl Splash {
    pub(super) fn new(ctx: &egui::Context) -> Option<Self> {
        if !system_allows_motion() {
            return None;
        }
        let icon = eframe::icon_data::from_png_bytes(include_bytes!(
            "../../assets/splash-workstations.png"
        ))
        .ok()?;
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [icon.width as usize, icon.height as usize],
            &icon.rgba,
        );
        Some(Self {
            started: None,
            artwork: ctx.load_texture("desk-switch-splash", pixels, egui::TextureOptions::LINEAR),
            tagline: crate::i18n::tr("Your computers. One workspace."),
        })
    }

    pub(super) fn next(&mut self, ctx: &egui::Context) -> Option<f32> {
        let dismissed = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                || input.pointer.any_pressed()
        });
        if dismissed {
            return None;
        }
        let elapsed = self.started.get_or_insert_with(Instant::now).elapsed();
        #[cfg(debug_assertions)]
        if elapsed.as_secs_f32() >= FINISH_AT
            && std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some()
        {
            eprintln!("Desk Switch splash duration: {} ms", elapsed.as_millis());
        }
        (elapsed.as_secs_f32() < FINISH_AT).then(|| {
            ctx.request_repaint_after(
                FRAME_INTERVAL.min(Duration::from_secs_f32(FINISH_AT).saturating_sub(elapsed)),
            );
            elapsed.as_secs_f32()
        })
    }

    pub(super) fn reveals_workspace(time: f32) -> bool {
        time >= REVEAL_AT
    }

    #[cfg(debug_assertions)]
    pub(super) fn valid_sample_time(time: f32) -> bool {
        (0.0..FINISH_AT).contains(&time)
    }

    pub(super) fn paint(&self, ui: &egui::Ui, time: f32) {
        let bounds = ui.max_rect();
        let painter = ui
            .ctx()
            .layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("launch"),
            ))
            .with_clip_rect(bounds);
        let opacity = 1.0 - smooth(REVEAL_AT, FINISH_AT, time);
        let scale = (bounds.width() / 760.0)
            .min(bounds.height() / 540.0)
            .min(1.0);
        let center = bounds.center() - Vec2::new(0.0, 52.0 * scale);

        artwork::backdrop(&painter, bounds, center, scale, time, opacity);
        let rise = ease_out(0.0, 0.62, time);
        let stage_center = center + Vec2::new(0.0, -22.0 + (1.0 - rise) * 9.0) * scale;
        let width = (632.0 + 32.0 * rise) * scale;
        let stage = Rect::from_center_size(stage_center, Vec2::new(width, width * (2.0 / 3.0)));
        painter.image(
            self.artwork.id(),
            stage,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(opacity),
        );
        artwork::handoff(&painter, stage, scale, time, opacity);
        self.paint_title(&painter, center, scale, opacity);
    }

    fn paint_title(&self, painter: &Painter, center: Pos2, scale: f32, opacity: f32) {
        let point = |height| center + Vec2::new(0.0, height * scale);
        painter.text(
            point(198.0),
            egui::Align2::CENTER_CENTER,
            "Desk Switch",
            FontId::proportional(41.0 * scale),
            Color32::from_rgb(239, 246, 255).gamma_multiply(opacity),
        );
        painter.text(
            point(233.0),
            egui::Align2::CENTER_CENTER,
            &self.tagline,
            FontId::proportional(16.0 * scale),
            Color32::from_rgb(173, 192, 220).gamma_multiply(opacity),
        );
    }
}

#[cfg(windows)]
fn system_allows_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW,
    };

    let mut enabled = 1;
    // SAFETY: this read-only query fills the local Win32 BOOL passed as pvParam.
    let success = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    success == 0 || enabled != 0
}

#[cfg(not(windows))]
fn system_allows_motion() -> bool {
    true
}

fn smooth(start: f32, end: f32, time: f32) -> f32 {
    let t = ((time - start) / (end - start)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn ease_out(start: f32, end: f32, time: f32) -> f32 {
    let remaining = 1.0 - ((time - start) / (end - start)).clamp(0.0, 1.0);
    1.0 - remaining.powi(3)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_and_pointer_press_each_skip_the_running_splash() {
        for event in [
            egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            egui::Event::PointerButton {
                pos: Pos2::new(72.0, 40.0),
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ] {
            let ctx = egui::Context::default();
            let Some(mut splash) = Splash::new(&ctx) else {
                continue;
            };
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(splash.next(ui.ctx()).is_some());
            });
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                assert!(splash.next(ui.ctx()).is_none());
            });
        }
    }
}
