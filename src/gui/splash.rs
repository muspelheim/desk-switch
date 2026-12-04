//! Runs the finite, foreground-only desktop launch animation: its clock, skipping and pacing.
//!
//! The scene itself, two steel monitors joined by a link that a cursor crosses, is drawn
//! procedurally in `scene` with the vertex-coloured meshes of `mesh`.

use eframe::egui::{self, LayerId};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

mod mesh;
mod scene;

use scene::timeline::{DISMISS, END, WORKSPACE_WARM};

const FRAME_INTERVAL: Duration = Duration::from_micros(16_667);

/// One moment of the intro: its time and how far a click or Esc has run the ending.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Frame {
    millis: f32,
    dismissed: f32,
}

impl Frame {
    #[cfg(any(test, debug_assertions))]
    pub(super) fn at(millis: f32) -> Self {
        Self {
            millis,
            dismissed: 0.0,
        }
    }

    /// The workspace is laid out and painted under the backdrop a moment before the iris opens
    /// onto it, so that the renderer has it ready and the iris opens without a stall.
    pub(super) fn builds_workspace(self) -> bool {
        self.millis >= WORKSPACE_WARM || self.dismissed > 0.0
    }

    /// The workspace shows once the iris starts to open onto it.
    #[cfg(test)]
    fn reveals_workspace(self) -> bool {
        scene::opening(self) > 0.0
    }
}

#[derive(Clone)]
pub(super) struct Splash {
    started: Option<Instant>,
    dismissed: Option<Instant>,
    caption: Arc<str>,
}

impl Splash {
    pub(super) fn new() -> Option<Self> {
        if !system_allows_motion() {
            return None;
        }
        Some(Self {
            started: None,
            dismissed: None,
            caption: crate::i18n::tr("Your computers. One workspace.").into(),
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

    /// The frame to paint now, or `None` once the intro has ended. A click or Esc runs the ending.
    pub(super) fn next(&mut self, ctx: &egui::Context) -> Option<Frame> {
        // The software host starts the clock after presenting the covered frame.
        // Eframe does not expose a swap callback on macOS.
        #[cfg(target_os = "macos")]
        self.frame_presented(Instant::now());
        if self.started.is_none() {
            return Some(Frame::default());
        }
        let pressed = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                || input.pointer.any_pressed()
        });
        let now = Instant::now();
        let frame = self.advance(now, pressed)?;
        let remaining = self.remaining(now);
        request_frame_after(ctx, ctx.viewport_id(), FRAME_INTERVAL.min(remaining));
        Some(frame)
    }

    /// The frame at `now` on the wall clock: a late paint skips ahead rather than stretching the intro.
    fn advance(&mut self, now: Instant, pressed: bool) -> Option<Frame> {
        let Some(started) = self.started else {
            return Some(Frame::default());
        };
        if pressed && self.dismissed.is_none() {
            self.dismissed = Some(now);
        }
        let millis = now.saturating_duration_since(started).as_secs_f32() * 1000.0;
        let dismissed = self.dismissed.map_or(0.0, |at| {
            now.saturating_duration_since(at).as_secs_f32() * 1000.0 / DISMISS
        });
        #[cfg(debug_assertions)]
        if millis >= END && std::env::var_os("DESK_SWITCH_RENDER_PROBE").is_some() {
            eprintln!("Desk Switch splash duration: {millis:.0} ms");
        }
        (millis < END && dismissed < 1.0).then(|| Frame {
            millis,
            dismissed: dismissed.min(1.0),
        })
    }

    fn remaining(&self, now: Instant) -> Duration {
        let end = self
            .started
            .map(|at| at + Duration::from_secs_f32(END / 1000.0));
        let ending = self
            .dismissed
            .map(|at| at + Duration::from_secs_f32(DISMISS / 1000.0));
        end.into_iter()
            .chain(ending)
            .min()
            .map_or(Duration::ZERO, |at| at.saturating_duration_since(now))
    }

    #[cfg(debug_assertions)]
    pub(super) fn valid_sample_time(time: f32) -> bool {
        (0.0..END / 1000.0).contains(&time)
    }

    /// Paints the scene above everything drawn in `ui` so far.
    pub(super) fn paint(&self, ui: &egui::Ui, frame: Frame) {
        scene::paint(ui, frame, "Desk Switch", &self.caption);
    }
}

/// The layer the scene is painted on, above the workspace.
fn layer() -> LayerId {
    LayerId::new(egui::Order::Foreground, egui::Id::new("launch"))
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

#[cfg(test)]
mod tests {
    use super::{scene::timeline::OPEN_START, *};
    use eframe::egui::Pos2;

    fn started() -> (Splash, Instant) {
        let start = Instant::now();
        let mut splash = Splash {
            started: None,
            dismissed: None,
            caption: "".into(),
        };
        assert!(splash.frame_presented(start));
        assert!(!splash.frame_presented(start + Duration::from_millis(5)));
        (splash, start)
    }

    fn after(start: Instant, millis: f32) -> Instant {
        start + Duration::from_secs_f32(millis / 1000.0)
    }

    #[test]
    fn the_workspace_stays_hidden_until_the_iris_opens() {
        for millis in [0.0, 15.0, 120.0, 800.0, OPEN_START - 1.0, OPEN_START] {
            assert!(!Frame::at(millis).reveals_workspace(), "{millis} ms");
            assert_eq!(
                Frame::at(millis).builds_workspace(),
                millis >= WORKSPACE_WARM
            );
        }
        assert!(Frame::at(OPEN_START + 1.0).reveals_workspace());
    }

    #[test]
    fn a_late_paint_skips_ahead_instead_of_stretching_the_intro() {
        let (mut splash, start) = started();
        assert_eq!(
            splash
                .advance(after(start, 250.0), false)
                .map(|f| f.millis.round()),
            Some(250.0)
        );
        assert!(splash.advance(after(start, END - 5.0), false).is_some());
        assert!(splash.advance(after(start, END + 1.0), false).is_none());
        assert!(
            splash
                .advance(start + Duration::from_secs(3), false)
                .is_none()
        );
    }

    #[test]
    fn a_click_runs_the_ending_at_once() {
        let (mut splash, start) = started();
        let pressed = after(start, 300.0);
        let frame = splash.advance(pressed, true).unwrap();
        assert!(!frame.reveals_workspace());
        let ending = splash
            .advance(after(pressed, DISMISS * 0.5), false)
            .unwrap();
        assert!(ending.reveals_workspace());
        assert!(ending.millis < OPEN_START);
        assert!(splash.remaining(after(pressed, DISMISS * 0.5)) <= Duration::from_millis(175));
        // A second click does not restart the ending.
        assert!(
            splash
                .advance(after(pressed, DISMISS * 0.9), true)
                .is_some()
        );
        assert!(
            splash
                .advance(after(pressed, DISMISS + 1.0), false)
                .is_none()
        );
    }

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
            let (mut splash, _) = started();
            let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                assert!(splash.next(ui.ctx()).is_some());
            });
            assert!(splash.dismissed.is_none());
            let input = egui::RawInput {
                events: vec![event],
                ..Default::default()
            };
            let _ = ctx.run_ui(input, |ui| {
                assert!(splash.next(ui.ctx()).is_some());
            });
            let pressed = splash.dismissed.expect("the press starts the ending");
            assert!(
                splash
                    .advance(after(pressed, DISMISS + 1.0), false)
                    .is_none()
            );
        }
    }
}
