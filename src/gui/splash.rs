//! Runs and paints the finite, foreground-only desktop launch animation.

use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, TextureHandle, Vec2};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod artwork;

// Keep a short beat for the receiving display to respond before revealing the workspace.
const REVEAL_AT: f32 = 1.43;
const FINISH_AT: f32 = 1.85;
const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);

#[derive(Clone)]
pub(super) struct Splash {
    started: Option<Instant>,
    tagline: Arc<str>,
}

#[derive(Clone)]
struct Artwork {
    workstations: TextureHandle,
    window: TextureHandle,
}

impl Artwork {
    fn for_theme(ctx: &egui::Context, dark: bool) -> Option<Self> {
        let id = egui::Id::new(("desk-switch-splash-artwork", dark));
        if let Some(artwork) = ctx.data(|data| data.get_temp::<Self>(id)) {
            return Some(artwork);
        }
        let (name, plate) = if dark {
            (
                "splash-workstations-dark",
                include_bytes!("../../assets/splash-handoff-workstations.png").as_slice(),
            )
        } else {
            (
                "splash-workstations-light",
                include_bytes!("../../assets/splash-handoff-workstations-light.png").as_slice(),
            )
        };
        let artwork = Self {
            workstations: load_texture(ctx, name, plate, dark)?,
            window: load_texture(
                ctx,
                "splash-window",
                include_bytes!("../../assets/splash-handoff-window.png"),
                false,
            )?,
        };
        ctx.data_mut(|data| data.insert_temp(id, artwork.clone()));
        Some(artwork)
    }
}

fn load_texture(
    ctx: &egui::Context,
    name: &str,
    png: &[u8],
    feather: bool,
) -> Option<TextureHandle> {
    let mut image = eframe::icon_data::from_png_bytes(png).ok()?;
    if feather {
        // Blend the opaque generated plate into the full-window backdrop.
        let width = image.width as usize;
        for (index, pixel) in image.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = (index % width) as f32 / (image.width - 1) as f32;
            let y = (index / width) as f32 / (image.height - 1) as f32;
            let sides = smooth(0.0, 0.045, x.min(1.0 - x));
            let top = smooth(0.015, 0.22, y);
            let bottom = 1.0 - smooth(0.84, 0.985, y);
            pixel[3] = (255.0 * sides * top * bottom).round() as u8;
        }
    }
    let pixels = egui::ColorImage::from_rgba_unmultiplied(
        [image.width as usize, image.height as usize],
        &image.rgba,
    );
    Some(ctx.load_texture(name, pixels, egui::TextureOptions::LINEAR))
}

impl Splash {
    pub(super) fn new() -> Option<Self> {
        if !system_allows_motion() {
            return None;
        }
        Some(Self {
            started: None,
            tagline: crate::i18n::tr("Your computers. One workspace.").into(),
        })
    }

    pub(super) fn frame_presented(&mut self, at: Instant) -> bool {
        if self.started.is_some() {
            return false;
        }
        self.started = Some(at);
        true
    }

    #[cfg(any(windows, target_os = "linux"))]
    pub(super) fn start_after_present(
        &mut self,
        ctx: &egui::Context,
        viewport: egui::ViewportId,
        at: Instant,
    ) {
        if self.frame_presented(at) {
            request_frame_after(ctx, viewport, FRAME_INTERVAL);
        }
    }

    pub(super) fn next(&mut self, ctx: &egui::Context) -> Option<f32> {
        // The software host starts the clock after presenting the covered frame.
        // Eframe does not expose a swap callback on macOS.
        #[cfg(target_os = "macos")]
        self.frame_presented(Instant::now());
        let Some(started) = self.started else {
            return Some(0.0);
        };
        let dismissed = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                || input.pointer.any_pressed()
        });
        if dismissed {
            return None;
        }
        let elapsed = started.elapsed();
        #[cfg(debug_assertions)]
        if elapsed.as_secs_f32() >= FINISH_AT
            && std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some()
        {
            eprintln!("Desk Switch splash duration: {} ms", elapsed.as_millis());
        }
        (elapsed.as_secs_f32() < FINISH_AT).then(|| {
            request_frame_after(
                ctx,
                ctx.viewport_id(),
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
        self.paint_scene(ui, time, false);
    }

    pub(super) fn paint_compact(&self, ui: &egui::Ui, time: f32) {
        self.paint_scene(ui, time, true);
    }

    fn paint_scene(&self, ui: &egui::Ui, time: f32, compact: bool) {
        let bounds = ui.max_rect();
        let dark = ui.visuals().dark_mode;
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
        let center = bounds.center() - Vec2::new(0.0, if compact { 42.0 } else { 52.0 }) * scale;

        artwork::backdrop(&painter, bounds, center, scale, time, opacity, dark);
        if let Some(artwork) = Artwork::for_theme(ui.ctx(), dark) {
            let rise = ease_out(0.0, 0.83, time);
            let stage_center = center + Vec2::new(0.0, -22.0 + (1.0 - rise) * 13.0) * scale;
            let width = (600.0 + 64.0 * rise) * scale;
            let stage = Rect::from_center_size(stage_center, Vec2::new(width, width * (2.0 / 3.0)));
            painter.image(
                artwork.workstations.id(),
                stage,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE.gamma_multiply(opacity),
            );
            artwork::handoff(
                &painter,
                stage,
                artwork.window.id(),
                scale,
                time,
                opacity,
                dark,
            );
        }
        self.paint_title(ui, &painter, center, scale, opacity, compact);
    }

    fn paint_title(
        &self,
        ui: &egui::Ui,
        painter: &Painter,
        center: Pos2,
        scale: f32,
        opacity: f32,
        compact: bool,
    ) {
        let colors = super::view::palette(ui);
        let point = |height| center + Vec2::new(0.0, height * scale);
        painter.text(
            point(if compact { 232.0 } else { 198.0 }),
            egui::Align2::CENTER_CENTER,
            "Desk Switch",
            FontId::proportional(if compact {
                (43.0 * scale).max(24.0)
            } else {
                41.0 * scale
            }),
            colors.ink.gamma_multiply(opacity),
        );
        if !compact {
            painter.text(
                point(233.0),
                egui::Align2::CENTER_CENTER,
                self.tagline.as_ref(),
                FontId::proportional(16.0 * scale),
                colors.muted.gamma_multiply(opacity),
            );
        }
    }
}

fn request_frame_after(ctx: &egui::Context, viewport: egui::ViewportId, delay: Duration) {
    // Egui subtracts predicted frame time before scheduling the native wake.
    // Compensate so that a finite 60 Hz splash does not redraw at every host refresh.
    let prediction = ctx.input_for(viewport, |input| input.predicted_dt);
    let prediction = Duration::try_from_secs_f32(prediction).unwrap_or_default();
    ctx.request_repaint_after_for(delay + prediction, viewport);
}

#[cfg(windows)]
pub(super) fn system_allows_motion() -> bool {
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

#[cfg(target_os = "linux")]
pub(super) fn system_allows_motion() -> bool {
    use gtk::gio::{Settings, SettingsBackend, SettingsSchemaSource, prelude::SettingsExt};
    SettingsSchemaSource::default()
        .and_then(|source| source.lookup("org.gnome.desktop.interface", true))
        .filter(|schema| schema.has_key("enable-animations"))
        .is_none_or(|schema| {
            Settings::new_full(&schema, None::<&SettingsBackend>, None).boolean("enable-animations")
        })
}

#[cfg(target_os = "macos")]
pub(super) fn system_allows_motion() -> bool {
    !objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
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
            let Some(mut splash) = Splash::new() else {
                continue;
            };
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(splash.next(ui.ctx()).is_some());
            });
            #[cfg(any(windows, target_os = "linux"))]
            assert!(splash.frame_presented(Instant::now()));
            assert!(!splash.frame_presented(Instant::now()));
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
