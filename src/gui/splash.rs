//! Runs and paints the finite, foreground-only desktop launch animation.

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Stroke, TextureHandle, Vec2};
use std::time::{Duration, Instant};

mod artwork;

// Let the handoff register, then return control to the workspace in under 1.6 s.
const REVEAL_AT: f32 = 1.14;
const FINISH_AT: f32 = 1.54;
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
        let icon =
            eframe::icon_data::from_png_bytes(include_bytes!("../../assets/splash-artwork.png"))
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
        if ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                || input.pointer.any_pressed()
        }) {
            return None;
        }
        let elapsed = self.started.get_or_insert_with(Instant::now).elapsed();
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
        artwork::handoff(&painter, center, scale, time, opacity);

        let rise = ease_out(0.02, 0.62, time);
        let icon_center = center + Vec2::new(-16.0 * (1.0 - rise), 17.0 * (1.0 - rise)) * scale;
        let settle = smooth(0.55, 0.82, time) - smooth(0.82, 1.03, time);
        let side = (218.0 + 26.0 * rise + 12.0 * settle) * scale;
        painter.image(
            self.artwork.id(),
            Rect::from_center_size(icon_center, Vec2::splat(side)),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE.gamma_multiply(opacity * ease_out(0.02, 0.35, time)),
        );
        artwork::signal(&painter, center, scale, time, opacity);
        self.paint_title(&painter, center, scale, time, opacity);
    }

    fn paint_title(&self, painter: &Painter, center: Pos2, scale: f32, time: f32, opacity: f32) {
        let title = ease_out(0.24, 0.83, time);
        let subtitle = ease_out(0.48, 0.97, time);
        let point = |height| center + Vec2::new(0.0, height * scale);
        painter.text(
            point(143.0 + (1.0 - title) * 18.0),
            egui::Align2::CENTER_CENTER,
            "Desk Switch",
            FontId::proportional(44.0 * scale),
            Color32::from_rgb(239, 246, 255).gamma_multiply(title * opacity),
        );
        painter.text(
            point(179.0 + (1.0 - subtitle) * 12.0),
            egui::Align2::CENTER_CENTER,
            &self.tagline,
            FontId::proportional(16.0 * scale),
            Color32::from_rgb(173, 192, 220).gamma_multiply(subtitle * opacity),
        );

        let sweep = smooth(0.42, 0.99, time);
        let track = point(216.0);
        let half = 86.0 * scale;
        painter.line_segment(
            [track - Vec2::X * half, track + Vec2::X * half],
            Stroke::new(
                1.0,
                Color32::from_rgb(66, 87, 130).gamma_multiply(subtitle * opacity),
            ),
        );
        let pulse = track + Vec2::X * (2.0 * sweep - 1.0) * half;
        let strength = (1.0 - smooth(0.98, 1.16, time)) * subtitle * opacity;
        artwork::glow(
            painter,
            pulse,
            Vec2::new(24.0, 7.0) * scale,
            Color32::from_rgb(100, 203, 255).gamma_multiply(strength),
        );
        painter.circle_filled(pulse, 2.0 * scale, Color32::WHITE.gamma_multiply(strength));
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
