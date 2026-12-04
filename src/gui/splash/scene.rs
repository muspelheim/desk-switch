//! The launch scene: two steel monitors joined by a link, and a cursor that crosses between them.
//!
//! The monitors settle in, the left screen comes on dimly with the cursor on it, and the cursor
//! glides over the gap, lighting the link node by node. On arrival it clicks: the right screen
//! comes on like a picture tube, the steel charges in the accent from there across the link to the
//! left monitor, and two rings leave the cursor. The scene then flies past the viewer while an iris
//! opens from the cursor onto the workspace.

use super::{
    Frame,
    mesh::{Canvas, Paint, mix, rounded_rect},
};
use crate::gui::view::palette;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

/// Milliseconds of intro time.
pub(super) mod timeline {
    pub(in crate::gui::splash) const BODY_START: f32 = 60.0;
    pub(in crate::gui::splash) const BODY_VISIBLE: f32 = 360.0;
    /// The left and right monitors spring into place one after the other.
    pub(in crate::gui::splash) const MONITORS: [f32; 2] = [60.0, 130.0];
    pub(in crate::gui::splash) const MONITOR_OPEN: f32 = 380.0;
    pub(in crate::gui::splash) const MONITOR_VISIBLE: f32 = 180.0;
    /// The left screen comes on dimly while it settles: a line, then the picture.
    pub(in crate::gui::splash) const LEFT_POWER: [f32; 3] = [170.0, 220.0, 300.0];
    pub(in crate::gui::splash) const LINK_START: f32 = 250.0;
    pub(in crate::gui::splash) const LINK_DRAWN: f32 = 470.0;
    pub(in crate::gui::splash) const NODE_STAGGER: f32 = 45.0;
    pub(in crate::gui::splash) const CURSOR_START: f32 = 240.0;
    pub(in crate::gui::splash) const CURSOR_FULL: f32 = 500.0;
    pub(in crate::gui::splash) const TITLE_START: f32 = 300.0;
    pub(in crate::gui::splash) const TITLE_VISIBLE: f32 = 560.0;
    pub(in crate::gui::splash) const RULE_START: f32 = 400.0;
    pub(in crate::gui::splash) const RULE_DRAWN: f32 = 680.0;
    pub(in crate::gui::splash) const CAPTION_START: f32 = 500.0;
    pub(in crate::gui::splash) const CAPTION_VISIBLE: f32 = 760.0;
    pub(in crate::gui::splash) const GLINT_START: f32 = 380.0;
    pub(in crate::gui::splash) const GLINT_END: f32 = 1080.0;
    /// The cursor crosses the gap between these times.
    pub(in crate::gui::splash) const GLIDE_START: f32 = 470.0;
    pub(in crate::gui::splash) const GLIDE_END: f32 = 800.0;
    /// On arrival the cursor clicks: it goes down and comes back up while the screen comes on.
    pub(in crate::gui::splash) const PRESS: f32 = 790.0;
    pub(in crate::gui::splash) const PRESS_LENGTH: f32 = 220.0;
    /// The right screen comes on as a line that widens, then opens to the full picture.
    pub(in crate::gui::splash) const POWER_START: f32 = 800.0;
    pub(in crate::gui::splash) const POWER_WIDE: f32 = 850.0;
    pub(in crate::gui::splash) const POWER_FULL: f32 = 930.0;
    pub(in crate::gui::splash) const CHARGE_START: f32 = 800.0;
    pub(in crate::gui::splash) const CHARGE_FULL: f32 = 910.0;
    pub(in crate::gui::splash) const CHARGE_FADE: f32 = 990.0;
    pub(in crate::gui::splash) const CHARGE_END: f32 = 1170.0;
    /// The charge reaches the link and then the left monitor this much later each.
    pub(in crate::gui::splash) const CHARGE_STAGGER: f32 = 45.0;
    pub(in crate::gui::splash) const PULSE_START: f32 = 810.0;
    pub(in crate::gui::splash) const PULSE_SECOND: f32 = 930.0;
    pub(in crate::gui::splash) const PULSE_LENGTH: f32 = 420.0;
    /// The left screen brightens to match the right one once the charge arrives over the link.
    pub(in crate::gui::splash) const LEFT_RISE: [f32; 2] = [880.0, 1020.0];
    pub(in crate::gui::splash) const TEXT_OUT_START: f32 = 1220.0;
    pub(in crate::gui::splash) const TEXT_OUT_END: f32 = 1390.0;
    /// The scene flies past the viewer and fades between these times.
    pub(in crate::gui::splash) const EXIT_START: f32 = 1350.0;
    pub(in crate::gui::splash) const EXIT_END: f32 = 1670.0;
    /// The workspace is built under the backdrop from this time on, ready for the iris.
    pub(in crate::gui::splash) const WORKSPACE_WARM: f32 = 1180.0;
    /// The iris opens from the cursor onto the workspace between this time and the end.
    pub(in crate::gui::splash) const OPEN_START: f32 = 1410.0;
    pub(in crate::gui::splash) const END: f32 = 1750.0;
    /// A click or Esc runs the ending over this time.
    pub(in crate::gui::splash) const DISMISS: f32 = 340.0;
}

use timeline::*;

const STANDARD: Curve = Curve(0.4, 0.0, 0.2, 1.0);
const DECELERATE: Curve = Curve(0.0, 0.0, 0.2, 1.0);
const ACCELERATE: Curve = Curve(0.4, 0.0, 1.0, 1.0);
const SPRING: Curve = Curve(0.22, 1.18, 0.36, 1.0);
const BACK: Curve = Curve(0.34, 1.56, 0.64, 1.0);

/// A CSS-style cubic bezier easing through (0, 0), two control points and (1, 1).
#[derive(Clone, Copy)]
struct Curve(f32, f32, f32, f32);

impl Curve {
    fn at(self, x: f32) -> f32 {
        if x <= 0.0 || x >= 1.0 {
            return x.clamp(0.0, 1.0);
        }
        let value = |t: f32, p: f32, q: f32| {
            let u = 1.0 - t;
            3.0 * u * u * t * p + 3.0 * u * t * t * q + t * t * t
        };
        let (mut low, mut high) = (0.0, 1.0);
        for _ in 0..18 {
            let middle = (low + high) * 0.5;
            if value(middle, self.0, self.2) < x {
                low = middle;
            } else {
                high = middle;
            }
        }
        value((low + high) * 0.5, self.1, self.3)
    }
}

pub(super) fn span(t: f32, from: f32, to: f32) -> f32 {
    ((t - from) / (to - from)).clamp(0.0, 1.0)
}

fn ease(t: f32, from: f32, to: f32) -> f32 {
    STANDARD.at(span(t, from, to))
}

/// `x` rounded to whole `steps`ths.
fn stepped(x: f32, steps: f32) -> f32 {
    (x * steps).round() / steps
}

fn charge(t: f32) -> f32 {
    ease(t, CHARGE_START, CHARGE_FULL) * (1.0 - ease(t, CHARGE_FADE, CHARGE_END))
}

/// A quick rise and a slower fall over 0..1, for a press.
fn bump(x: f32) -> f32 {
    if x <= 0.0 || x >= 1.0 {
        0.0
    } else if x < 0.3 {
        STANDARD.at(x / 0.3)
    } else {
        ((1.0 - x) / 0.7).powi(2)
    }
}

/// How far the iris has opened at this frame, 0..1 before easing.
pub(super) fn opening(frame: Frame) -> f32 {
    span(frame.millis, OPEN_START, END).max(frame.dismissed)
}

// The mark in its own units: 264 wide and 92 tall, the screens' centers at SCREEN_Y.
const MARK_WIDTH: f32 = 264.0;
const MARK_HEIGHT: f32 = 92.0;
/// The tallest the mark is drawn, in points; smaller windows scale it down.
const MARK_POINTS: f32 = 156.0;
const SCREENS: [f32; 2] = [58.0, 206.0];
const SCREEN_Y: f32 = 36.0;
const SCREEN_HALF: Vec2 = vec2(50.0, 32.0);
const SCREEN_RADIUS: f32 = 7.0;
const RIM: f32 = 3.2;
const CHIN: f32 = 5.0;
const LINK: [f32; 2] = [107.0, 157.0];
const NODES: [f32; 3] = [120.0, 132.0, 144.0];
/// Where the cursor's tip starts on the left screen, bends over the gap and lands on the right one.
const START: Pos2 = pos2(51.0, 29.0);
const BEND: Pos2 = pos2(125.0, -22.0);
const FOCUS: Pos2 = pos2(199.0, 29.0);
/// A pointer arrow with its tip at the origin, and its triangles.
const ARROW: [Pos2; 7] = [
    pos2(0.0, 0.0),
    pos2(0.0, 17.6),
    pos2(4.2, 13.7),
    pos2(7.0, 19.9),
    pos2(9.7, 18.7),
    pos2(6.9, 12.6),
    pos2(12.3, 12.6),
];
const ARROW_TRIANGLES: [[usize; 3]; 5] = [[0, 1, 2], [0, 2, 5], [0, 5, 6], [2, 3, 4], [2, 4, 5]];
const WHITE: Color32 = Color32::WHITE;
const BLACK: Color32 = Color32::BLACK;
const WARM: Color32 = Color32::from_rgb(0xe1, 0xc9, 0x92);
/// How much of the iris and its feathered edge is clear.
const IRIS_CLEAR: f32 = 0.68;
/// How bright a screen stays once it is on; the charge lights it fully for a moment.
const SCREEN_ON: f32 = 0.72;
const SCREEN_DIM: f32 = 0.5;
const FLIGHT: f32 = 0.32;

const TITLE_SIZE: f32 = 25.0;
const TITLE_HEIGHT: f32 = 30.0;
const CAPTION_SIZE: f32 = 14.0;
const RULE_HALF: f32 = 96.0;
const RULE_NODES: [f32; 4] = [-72.0, -24.0, 24.0, 72.0];

/// Where the scene sits in a window or popup of the given size.
pub(super) struct Layout {
    bounds: Rect,
    origin: Pos2,
    scale: f32,
    title_top: f32,
    rule_y: f32,
    caption_top: f32,
}

impl Layout {
    pub(super) fn new(bounds: Rect) -> Self {
        let text = 16.0 + TITLE_HEIGHT + 12.0 + 12.0 + 18.0;
        let scale = (MARK_POINTS / MARK_HEIGHT)
            .min((bounds.width() - 40.0) / MARK_WIDTH)
            .min((bounds.height() - 40.0 - text) / MARK_HEIGHT)
            .max(0.2);
        let mark = MARK_HEIGHT * scale;
        let top = bounds.top() + ((bounds.height() - mark - text) * 0.5).max(0.0);
        let origin = pos2(bounds.center().x - MARK_WIDTH * 0.5 * scale, top);
        let title_top = top + mark + 16.0;
        let rule_y = title_top + TITLE_HEIGHT + 12.0;
        Self {
            bounds,
            origin,
            scale,
            title_top,
            rule_y,
            caption_top: rule_y + 12.0,
        }
    }

    /// The cursor's tip on the right screen: the scene flies past the viewer and the iris opens here.
    pub(super) fn focus(&self) -> Pos2 {
        self.origin + FOCUS.to_vec2() * self.scale
    }
}

/// Maps mark units to points, with the scene's flight toward the viewer applied around the focus.
#[derive(Clone, Copy)]
struct View {
    origin: Pos2,
    scale: f32,
}

impl View {
    fn at(&self, point: Pos2) -> Pos2 {
        self.origin + point.to_vec2() * self.scale
    }

    /// The view of a part that grows by `grow` around `anchor` and sits `rise` units lower.
    fn part(&self, anchor: Pos2, grow: f32, rise: f32) -> Self {
        let origin = self.at(anchor + vec2(0.0, rise)) - anchor.to_vec2() * self.scale * grow;
        Self {
            origin,
            scale: self.scale * grow,
        }
    }
}

/// The three tones the steel is mixed from, and the colours around it.
struct Colors {
    window: Color32,
    accent: Color32,
    /// The deep blue of the lit screens' edges.
    deep: Color32,
    ink: Color32,
    muted: Color32,
    dark: Color32,
    body: Color32,
    light: Color32,
    glass: Color32,
    shadow: f32,
    /// How far the charge tints the steel; the light steel stops earlier to stay steel.
    charge_depth: f32,
}

impl Colors {
    fn new(ui: &egui::Ui) -> Self {
        let p = palette(ui);
        let dark_mode = ui.visuals().dark_mode;
        let (window, accent) = (p.bg, p.accent);
        let steel = mix(p.muted, p.line, 0.30);
        let (dark, body, light, glass, shadow) = if dark_mode {
            (
                mix(mix(steel, window, 0.78), accent, 0.12),
                mix(steel, window, 0.32),
                mix(steel, WHITE, 0.86),
                window,
                0.65,
            )
        } else {
            (
                mix(p.ink, accent, 0.25),
                mix(p.muted, accent, 0.25),
                mix(accent, window, 0.70),
                mix(p.ink, accent, 0.18),
                0.22,
            )
        };
        Self {
            window,
            accent,
            deep: mix(p.primary, BLACK, if dark_mode { 0.35 } else { 0.2 }),
            ink: p.ink,
            muted: p.muted,
            dark,
            body,
            light,
            glass,
            shadow,
            charge_depth: if dark_mode { 0.82 } else { 0.5 },
        }
    }

    fn tone(&self, level: f32) -> Color32 {
        if level < 0.5 {
            mix(self.dark, self.body, level * 2.0)
        } else {
            mix(self.body, self.light, (level - 0.5) * 2.0)
        }
    }

    /// The steel multiplied by the accent: bevels and shadows stay while it takes the accent colour.
    fn charged(&self, color: Color32) -> Color32 {
        let channel = |c: u8, a: u8| ((u16::from(c) * u16::from(a)) / 255) as u8;
        Color32::from_rgba_premultiplied(
            channel(color.r(), self.accent.r()),
            channel(color.g(), self.accent.g()),
            channel(color.b(), self.accent.b()),
            color.a(),
        )
    }
}

/// Paints the scene at `frame` over the whole of `ui`.
pub(super) fn paint(ui: &egui::Ui, frame: Frame, title: &str, caption: &str) {
    let bounds = ui.max_rect();
    let painter = ui
        .ctx()
        .layer_painter(super::layer())
        .with_clip_rect(bounds);
    let pixel = 1.0 / ui.ctx().pixels_per_point();
    let colors = Colors::new(ui);
    let layout = Layout::new(bounds);
    let mut canvas = Canvas::new(&painter, pixel);
    Scene {
        t: frame.millis,
        colors: &colors,
        layout: &layout,
        open: STANDARD.at(opening(frame)),
        leave: span(frame.millis, EXIT_START, EXIT_END).max(frame.dismissed),
    }
    .draw(&mut canvas, title, caption);
}

struct Scene<'a> {
    t: f32,
    colors: &'a Colors,
    layout: &'a Layout,
    open: f32,
    leave: f32,
}

impl Scene<'_> {
    fn draw(&self, canvas: &mut Canvas, title: &str, caption: &str) {
        let t = self.t;
        let c = self.colors;
        let layout = self.layout;
        let out = 1.0 - STANDARD.at(self.leave);
        let reveal = ease(t, BODY_START, BODY_VISIBLE);
        let bounds = layout.bounds;
        let focus = layout.focus();
        let edge = bounds.width().min(bounds.height());
        let cool_center = pos2(
            bounds.left() + bounds.width() * 0.94,
            bounds.top() + bounds.height() * 0.06,
        );
        let warm_center = pos2(
            bounds.left() + bounds.width() * 0.03,
            bounds.top() + bounds.height() * 0.98,
        );
        if self.open <= 0.0 {
            // The backdrop and its corner lights stay still from the first frame until the text
            // leaves, so the renderer keeps them from frame to frame; they fade out before the iris.
            canvas.fill(
                &[
                    bounds.left_top(),
                    bounds.right_top(),
                    bounds.right_bottom(),
                    bounds.left_bottom(),
                ],
                &[],
                &Paint::solid(c.window),
            );
            canvas.split();
            let lights = stepped(1.0 - ease(t, TEXT_OUT_START, OPEN_START), 6.0);
            if lights > 0.0 {
                canvas.glow(
                    cool_center,
                    Vec2::splat(edge * 1.1),
                    &[
                        (0.0, c.accent.gamma_multiply(0.09 * lights)),
                        (0.5, c.accent.gamma_multiply(0.025 * lights)),
                        (1.0, Color32::TRANSPARENT),
                    ],
                );
                canvas.split();
                canvas.glow(
                    warm_center,
                    Vec2::splat(edge * 0.85),
                    &[
                        (0.0, WARM.gamma_multiply(0.035 * lights)),
                        (1.0, Color32::TRANSPARENT),
                    ],
                );
                canvas.split();
            }
        } else if self.open < 1.0 {
            let reach = [
                bounds.left_top(),
                bounds.right_top(),
                bounds.left_bottom(),
                bounds.right_bottom(),
            ]
            .into_iter()
            .map(|corner| corner.distance(focus))
            .fold(0.0, f32::max);
            let hole = (reach * self.open / IRIS_CLEAR).max(1.0);
            canvas.backdrop(bounds, focus, hole, IRIS_CLEAR, c.window);
            canvas.split();
        }
        if reveal <= 0.0 || out <= 0.0 {
            return;
        }

        let flight = 1.0 + FLIGHT * ACCELERATE.at(self.leave);
        let view = View {
            origin: focus + (layout.origin - focus) * flight,
            scale: layout.scale * flight,
        };
        let opacity = reveal * out;
        let charge_now = charge(t);
        let power = ease(t, POWER_START, POWER_FULL);
        // The large soft lights stay in place and change in a few steps, so the renderer redraws
        // them only now and then; a step is too small to see.
        let still = View {
            origin: layout.origin,
            scale: layout.scale,
        };
        let halo = stepped(opacity, 10.0);
        canvas.glow(
            still.at(pos2(MARK_WIDTH * 0.5, SCREEN_Y + 8.0)),
            vec2(MARK_WIDTH * 0.62, MARK_HEIGHT * 1.25) * still.scale,
            &[
                (0.0, mix(c.window, c.accent, 0.30).gamma_multiply(halo)),
                (
                    0.5,
                    mix(c.window, c.accent, 0.13).gamma_multiply(0.64 * halo),
                ),
                (1.0, Color32::TRANSPARENT),
            ],
        );
        canvas.split();
        // The screen lights the room once it is on, brightest at the charge.
        let room = stepped(charge_now.max(power * 0.3) * out, 16.0);
        if room > 0.0 {
            canvas.glow(
                focus,
                Vec2::splat(MARK_HEIGHT * 1.2 * still.scale),
                &[
                    (0.0, c.accent.gamma_multiply(0.42 * room)),
                    (0.45, c.accent.gamma_multiply(0.13 * room)),
                    (1.0, Color32::TRANSPARENT),
                ],
            );
            canvas.split();
        }
        for (begin, brightness) in [(PULSE_START, 1.0), (PULSE_SECOND, 0.7)] {
            let pulse = span(t, begin, begin + PULSE_LENGTH);
            if pulse > 0.0 && pulse < 1.0 {
                let radius = MARK_HEIGHT * view.scale * (0.08 + 1.05 * STANDARD.at(pulse));
                canvas.halo_line(
                    view.at(FOCUS),
                    radius,
                    1.5,
                    c.accent
                        .gamma_multiply(0.5 * (1.0 - pulse).powi(2) * brightness * out),
                );
                canvas.split();
            }
        }

        let glint = self.glint(&view);
        for side in 0..2 {
            self.monitor(canvas, view, side, out, glint);
            canvas.split();
        }
        self.link(canvas, view, out, glint);
        canvas.split();
        self.cursor(canvas, view, out, power, glint);
        canvas.split();
        self.text(canvas, title, caption, charge_now, out);
    }

    /// One diagonal stripe of light that sweeps across all the steel.
    fn glint(&self, view: &View) -> Option<Paint> {
        if !(GLINT_START..=GLINT_END).contains(&self.t) {
            return None;
        }
        let x = -70.0 + (MARK_WIDTH + 140.0) * span(self.t, GLINT_START, GLINT_END);
        let across = vec2(30.0, -17.0).normalized() * 15.0;
        let center = pos2(x, SCREEN_Y + 10.0);
        let shine = mix(WHITE, self.colors.accent, 0.10);
        Some(Paint::linear(
            view.at(center - across),
            view.at(center + across),
            &[
                (0.0, Color32::TRANSPARENT),
                (0.5, shine),
                (1.0, Color32::TRANSPARENT),
            ],
        ))
    }

    fn monitor(
        &self,
        canvas: &mut Canvas,
        view: View,
        side: usize,
        out: f32,
        glint: Option<Paint>,
    ) {
        let t = self.t;
        let c = self.colors;
        let start = MONITORS[side];
        let opacity = ease(t, start, start + MONITOR_VISIBLE) * out;
        if opacity <= 0.0 {
            return;
        }
        let settle = SPRING.at(span(t, start, start + MONITOR_OPEN));
        let x = SCREENS[side];
        let view = view.part(
            pos2(x, SCREEN_Y + 20.0),
            0.86 + 0.14 * settle,
            7.0 * (1.0 - settle),
        );
        let at = |x: f32, y: f32| view.at(pos2(x, y));
        // The right monitor charges first; the charge reaches the left one over the link.
        let charge_now = charge(t - CHARGE_STAGGER * 2.0 * (1 - side) as f32);

        canvas.glow(
            at(x, 87.8),
            vec2(32.0, 3.4) * view.scale,
            &[
                (0.0, BLACK.gamma_multiply(c.shadow * opacity)),
                (1.0, Color32::TRANSPARENT),
            ],
        );
        let neck = [
            at(x - 4.4, 64.0),
            at(x + 4.4, 64.0),
            at(x + 6.0, 83.6),
            at(x - 6.0, 83.6),
        ];
        let rod = Paint::linear(
            at(x - 6.0, 0.0),
            at(x + 6.0, 0.0),
            &[
                (0.0, c.tone(0.42)),
                (0.5, c.tone(0.96)),
                (1.0, c.tone(0.50)),
            ],
        );
        self.steel(canvas, &neck, &[], rod, opacity, charge_now, glint);
        let foot = rounded_rect(
            Rect::from_min_max(at(x - 23.0, 82.6), at(x + 23.0, 86.9)),
            2.1 * view.scale,
            4,
            [6, 1],
        );
        let plinth = Paint::linear(
            at(0.0, 82.6),
            at(0.0, 86.9),
            &[
                (0.0, c.tone(1.0)),
                (0.35, c.tone(0.70)),
                (0.75, c.tone(0.30)),
                (1.0, c.tone(0.48)),
            ],
        );
        self.steel(canvas, &foot, &[], plinth, opacity, charge_now, glint);
        canvas.split();

        let outer = Rect::from_center_size(at(x, SCREEN_Y), SCREEN_HALF * 2.0 * view.scale);
        let inner = Rect::from_min_max(
            outer.min + Vec2::splat(RIM * view.scale),
            outer.max - vec2(RIM, CHIN) * view.scale,
        );
        let corner = SCREEN_RADIUS * view.scale;
        let bezel = rounded_rect(outer, corner, 8, [8, 5]);
        let glass_outline = rounded_rect(inner, corner - RIM * view.scale, 8, [8, 5]);
        // The glass is nearly black until its screen comes on, with a faint reflection at the top left.
        let glass_center = at(x, SCREEN_Y - 6.0);
        let reach = SCREEN_HALF.x * 1.15 * view.scale;
        let (glass, body) = (c.glass, c.body);
        canvas.shade(&glass_outline, glass_center, 4, |p| {
            let d = p.distance(glass_center) / reach;
            let color = if d < 0.45 {
                mix(mix(glass, body, 0.22), mix(glass, body, 0.10), d / 0.45)
            } else {
                mix(
                    mix(glass, body, 0.10),
                    mix(glass, BLACK, 0.35),
                    (d - 0.45) / 0.55,
                )
            };
            color.gamma_multiply(opacity)
        });
        canvas.fill(
            &glass_outline,
            &[],
            &Paint::linear(
                outer.min,
                at(x - 6.0, SCREEN_Y + 14.0),
                &[
                    (0.0, c.light.gamma_multiply(0.10 * opacity)),
                    (0.55, c.light.gamma_multiply(0.035 * opacity)),
                    (1.0, Color32::TRANSPARENT),
                ],
            ),
        );
        let power = self.picture(canvas, side, inner, corner - RIM * view.scale, opacity);
        if let Some(glint) = glint
            && power < 1.0
        {
            canvas.fill(
                &glass_outline,
                &[],
                &glint.map(|color| color.gamma_multiply(0.22 * (1.0 - power) * opacity)),
            );
        }

        let bevel = Paint::linear(
            outer.min,
            outer.max,
            &[
                (0.0, c.tone(1.0)),
                (0.30, c.tone(0.78)),
                (0.68, c.tone(0.30)),
                (1.0, c.tone(0.66)),
            ],
        );
        canvas.ring(
            &bezel,
            &glass_outline,
            &bevel.map(|color| color.gamma_multiply(opacity)),
        );
        let tint = opacity * charge_now * c.charge_depth;
        if tint > 0.0 {
            canvas.ring(
                &bezel,
                &glass_outline,
                &bevel.map(|color| c.charged(color).gamma_multiply(tint)),
            );
        }
        // A dark line where the glass meets the steel and a bright one on the outer edge.
        canvas.shape(Shape::closed_line(
            glass_outline.clone(),
            Stroke::new(
                0.5 * view.scale,
                c.tone(0.08).gamma_multiply(0.85 * opacity),
            ),
        ));
        canvas.shape(Shape::closed_line(
            rounded_rect(
                outer.shrink(0.2 * view.scale),
                corner - 0.2 * view.scale,
                8,
                [8, 5],
            ),
            Stroke::new(0.4 * view.scale, c.tone(1.0).gamma_multiply(0.5 * opacity)),
        ));
        if let Some(glint) = glint {
            canvas.ring(
                &bezel,
                &glass_outline,
                &glint.map(|color| color.gamma_multiply((0.66 - 0.30 * charge_now) * opacity)),
            );
        }
    }

    /// The picture of a screen coming on like a tube: a bright line across the middle widens, then
    /// opens to the whole glass and stays lit. Answers how far the picture is on, 0..1.
    fn picture(
        &self,
        canvas: &mut Canvas,
        side: usize,
        glass: Rect,
        radius: f32,
        opacity: f32,
    ) -> f32 {
        let t = self.t;
        let c = self.colors;
        let (wide, tall, level) = if side == 0 {
            let [start, wide, full] = LEFT_POWER;
            let rise = ease(t, LEFT_RISE[0], LEFT_RISE[1]);
            let flash = charge(t - 2.0 * CHARGE_STAGGER);
            (
                DECELERATE.at(span(t, start, wide)),
                DECELERATE.at(span(t, wide - 20.0, full)),
                SCREEN_DIM + (SCREEN_ON - SCREEN_DIM) * rise + (1.0 - SCREEN_ON) * flash,
            )
        } else {
            (
                DECELERATE.at(span(t, POWER_START, POWER_WIDE)),
                DECELERATE.at(span(t, POWER_WIDE - 30.0, POWER_FULL)),
                SCREEN_ON + (1.0 - SCREEN_ON) * charge(t),
            )
        };
        if wide <= 0.0 {
            return 0.0;
        }
        let center = glass.center();
        let half = vec2(
            glass.width() * 0.5 * (0.08 + 0.92 * wide),
            (glass.height() * 0.5 * tall).max(0.7 * self.layout.scale),
        );
        let lit = Rect::from_center_size(center, half * 2.0);
        let reach = glass.width() * 0.55;
        let strength = level * wide * opacity;
        let (accent, bright, deep) = (
            mix(c.accent, c.deep, 0.45),
            mix(c.accent, WHITE, 0.18),
            c.deep,
        );
        canvas.shade(
            &rounded_rect(lit, radius.min(half.y), 6, [6, 3]),
            center,
            4,
            |p| {
                let d = p.distance(center) / reach;
                let color = if d < 0.42 {
                    mix(bright, accent, d / 0.42)
                } else {
                    mix(accent, deep, (d - 0.42) / 0.58)
                };
                color.gamma_multiply(strength)
            },
        );
        let line = wide * (1.0 - tall);
        if line > 0.0 {
            let thin = 0.6 * self.layout.scale;
            let beam = Rect::from_center_size(center, vec2(half.x * 2.0, thin * 2.0));
            canvas.fill(
                &rounded_rect(beam, thin, 3, [2, 1]),
                &[],
                &Paint::solid(mix(c.accent, WHITE, 0.75).gamma_multiply(line * opacity)),
            );
        }
        wide * tall
    }

    /// The link between the monitors: a steel bar with three nodes that light as the cursor passes.
    fn link(&self, canvas: &mut Canvas, view: View, out: f32, glint: Option<Paint>) {
        let t = self.t;
        let c = self.colors;
        let drawn = ease(t, LINK_START, LINK_DRAWN);
        let opacity = drawn.min(1.0).sqrt() * out;
        if drawn <= 0.0 {
            return;
        }
        let charge_now = charge(t - CHARGE_STAGGER);
        let at = |x: f32, y: f32| view.at(pos2(x, y));
        let end = LINK[0] + (LINK[1] - LINK[0]) * drawn;
        let bar = [
            at(LINK[0], SCREEN_Y - 1.2),
            at(end, SCREEN_Y - 1.2),
            at(end, SCREEN_Y + 1.2),
            at(LINK[0], SCREEN_Y + 1.2),
        ];
        let paint = Paint::linear(
            at(0.0, SCREEN_Y - 1.2),
            at(0.0, SCREEN_Y + 1.2),
            &[
                (0.0, c.tone(0.95)),
                (0.5, c.tone(0.40)),
                (1.0, c.tone(0.80)),
            ],
        );
        self.steel(canvas, &bar, &[], paint, opacity, charge_now, glint);

        // The lit part follows the cursor across and stays lit once it has arrived.
        let travel = self.travel();
        let head = (START.x + (FOCUS.x - START.x) * travel).clamp(LINK[0], end);
        if head > LINK[0] {
            let strength = (0.75 + 0.25 * charge_now) * out;
            let spine = (0..=12)
                .map(|step| at(LINK[0] + (head - LINK[0]) * step as f32 / 12.0, SCREEN_Y))
                .collect::<Vec<_>>();
            for (half, alpha) in [(4.0, 0.22), (0.9, 1.0)] {
                let color = c.accent.gamma_multiply(alpha * strength);
                canvas.ribbon(
                    &spine
                        .iter()
                        .map(|&p| (p, half * view.scale, color))
                        .collect::<Vec<_>>(),
                );
            }
        }

        for (index, &x) in NODES.iter().enumerate() {
            let begin = LINK_START + 60.0 + index as f32 * NODE_STAGGER;
            let pop = BACK.at(span(t, begin, begin + 260.0));
            if pop <= 0.0 {
                continue;
            }
            let shown = ease(t, begin, begin + 120.0) * out;
            let passed = (START.x + (FOCUS.x - START.x) * travel - x) / 10.0;
            let lit = STANDARD.at(passed.clamp(0.0, 1.0)) * out;
            let center = at(x, SCREEN_Y);
            if lit > 0.0 {
                canvas.glow(
                    center,
                    Vec2::splat(11.0 * view.scale),
                    &[
                        (
                            0.0,
                            c.accent.gamma_multiply((0.50 + 0.30 * charge_now) * lit),
                        ),
                        (0.45, c.accent.gamma_multiply(0.15 * lit)),
                        (1.0, Color32::TRANSPARENT),
                    ],
                );
            }
            let radius = 3.1 * pop * view.scale;
            let bead = circle(center, radius, 20);
            let highlight = center + vec2(-0.35, -0.45) * radius;
            for (strength, tint) in [
                (shown, false),
                (shown * lit.max(charge_now) * c.charge_depth, true),
            ] {
                if strength <= 0.0 {
                    continue;
                }
                canvas.shade(&bead, highlight, 3, |p| {
                    let d = p.distance(highlight) / (radius * 1.5);
                    let level = if d < 0.55 {
                        1.0 - 0.34 * d / 0.55
                    } else {
                        0.66 - 0.50 * (d - 0.55) / 0.45
                    };
                    let color = c.tone(level);
                    if tint {
                        mix(c.charged(color), mix(c.accent, WHITE, 0.55), 0.55)
                    } else {
                        color
                    }
                    .gamma_multiply(strength)
                });
            }
            if lit > 0.0 {
                canvas.glow(
                    center,
                    Vec2::splat(1.6 * view.scale),
                    &[
                        (0.0, mix(c.accent, WHITE, 0.7).gamma_multiply(lit)),
                        (0.6, mix(c.accent, WHITE, 0.4).gamma_multiply(0.8 * lit)),
                        (1.0, Color32::TRANSPARENT),
                    ],
                );
            }
        }
    }

    /// How far the cursor has crossed, 0..1.
    fn travel(&self) -> f32 {
        STANDARD.at(span(self.t, GLIDE_START, GLIDE_END))
    }

    fn cursor(&self, canvas: &mut Canvas, view: View, out: f32, power: f32, glint: Option<Paint>) {
        let t = self.t;
        let c = self.colors;
        let visible = ease(t, CURSOR_START, CURSOR_START + 160.0) * out;
        if visible <= 0.0 {
            return;
        }
        let travel = self.travel();
        let charge_now = charge(t);

        // A short trail in the accent behind the cursor that catches up with it on arrival.
        let gathered = ease(t, GLIDE_END - 20.0, GLIDE_END + 150.0);
        let length = 0.26 * ease(t, GLIDE_START, GLIDE_START + 90.0) * (1.0 - gathered);
        let tail = (travel - length).max(0.0);
        if travel - tail > 0.004 {
            let steps = 28;
            let spine = (0..=steps)
                .map(|step| {
                    let k = step as f32 / steps as f32;
                    (view.at(bend(tail + (travel - tail) * k)), k)
                })
                .collect::<Vec<_>>();
            canvas.ribbon(
                &spine
                    .iter()
                    .map(|&(p, k)| {
                        (
                            p,
                            (1.5 + 5.5 * k) * view.scale,
                            c.accent.gamma_multiply(0.32 * k * out),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
            canvas.ribbon(
                &spine
                    .iter()
                    .map(|&(p, k)| {
                        (
                            p,
                            (0.4 + 1.5 * k) * view.scale,
                            mix(c.accent, WHITE, 0.3 * k).gamma_multiply(k.sqrt() * out),
                        )
                    })
                    .collect::<Vec<_>>(),
            );
        }
        let tip = view.at(bend(travel));
        let moving = ease(t, GLIDE_START, GLIDE_START + 100.0) * (1.0 - gathered);
        if moving > 0.0 {
            canvas.glow(
                tip,
                Vec2::splat(13.0 * view.scale),
                &[
                    (0.0, c.accent.gamma_multiply(0.38 * moving * out)),
                    (1.0, Color32::TRANSPARENT),
                ],
            );
        }

        let pop = BACK.at(span(t, CURSOR_START, CURSOR_FULL));
        let press = 1.0 - 0.14 * bump(span(t, PRESS, PRESS + PRESS_LENGTH));
        let size = 1.06 * pop * press * view.scale;
        if size <= 0.0 {
            return;
        }
        let arrow = |offset: Vec2| ARROW.map(|p| tip + (p.to_vec2() + offset) * size);
        canvas.fill(
            &arrow(vec2(0.7, 1.2)),
            &ARROW_TRIANGLES,
            &Paint::solid(BLACK.gamma_multiply(if c.shadow > 0.5 { 0.5 } else { 0.24 } * visible)),
        );
        let outline = arrow(Vec2::ZERO);
        let face = Paint::linear(
            outline[0],
            tip + vec2(10.0, 19.0) * size,
            &[
                (0.0, c.tone(1.0)),
                (0.45, c.tone(0.84)),
                (1.0, c.tone(0.50)),
            ],
        );
        self.steel(
            canvas,
            &outline,
            &ARROW_TRIANGLES,
            face,
            visible,
            charge_now,
            glint,
        );
        // The cursor turns to light while the screen comes on behind it.
        let shine = (power * 0.55).max(charge_now * 0.85);
        if shine > 0.0 {
            canvas.fill(
                &outline,
                &ARROW_TRIANGLES,
                &Paint::solid(mix(c.light, WHITE, 0.7).gamma_multiply(shine * visible)),
            );
        }
        canvas.shape(Shape::closed_line(
            outline.to_vec(),
            Stroke::new(0.5 * size, c.tone(0.98).gamma_multiply(0.7 * visible)),
        ));
    }

    /// The name, a link of four devices lighting in turn, and the tagline.
    fn text(&self, canvas: &mut Canvas, title: &str, caption: &str, charge_now: f32, out: f32) {
        let t = self.t;
        let c = self.colors;
        let layout = self.layout;
        let center = layout.bounds.center().x;
        let pixel = canvas.pixel;
        // Clear the text before the workspace's own labels appear through the iris.
        let fade = (1.0 - ease(t, TEXT_OUT_START, TEXT_OUT_END)) * out;
        if fade <= 0.0 {
            return;
        }
        let shown = ease(t, TITLE_START, TITLE_VISIBLE);
        if shown > 0.0 {
            let color = mix(c.ink, c.accent, charge_now * 0.85).gamma_multiply(shown * fade);
            let painter = canvas.painter();
            // A second pass one pixel over gives the light default face the weight of a title.
            for offset in [0.0, pixel] {
                painter.text(
                    pos2(center + offset, layout.title_top + 6.0 * (1.0 - shown)),
                    Align2::CENTER_TOP,
                    title,
                    FontId::proportional(TITLE_SIZE),
                    color,
                );
            }
        }

        let drawn = ease(t, RULE_START, RULE_DRAWN);
        if drawn > 0.0 {
            let y = layout.rule_y;
            let tint = c.accent.gamma_multiply((0.55 + 0.45 * charge_now) * fade);
            let line = Rect::from_min_max(
                pos2(center - RULE_HALF * drawn, y - 1.0),
                pos2(center + RULE_HALF * drawn, y + 1.0),
            );
            canvas.fill(
                &[
                    line.left_top(),
                    line.right_top(),
                    line.right_bottom(),
                    line.left_bottom(),
                ],
                &[],
                &Paint::linear(
                    pos2(center - RULE_HALF, y),
                    pos2(center + RULE_HALF, y),
                    &[
                        (0.0, Color32::TRANSPARENT),
                        (0.5, tint),
                        (1.0, Color32::TRANSPARENT),
                    ],
                ),
            );
            let travel = self.travel();
            for (index, &offset) in RULE_NODES.iter().enumerate() {
                let distance = offset.abs() / RULE_HALF;
                let appear = ((drawn - distance) * 6.0).clamp(0.0, 1.0) * fade;
                if appear <= 0.0 {
                    continue;
                }
                let point = pos2(center + offset, y);
                let turn = (index as f32 + 0.6) / RULE_NODES.len() as f32;
                let lit = STANDARD.at(((travel - turn) * 9.0).clamp(0.0, 1.0)) * appear;
                if lit > 0.0 {
                    canvas.glow(
                        point,
                        Vec2::splat(13.0),
                        &[
                            (
                                0.0,
                                c.accent
                                    .gamma_multiply(0.42 * (0.55 + 0.45 * charge_now) * lit),
                            ),
                            (1.0, Color32::TRANSPARENT),
                        ],
                    );
                }
                canvas.halo_line(
                    point,
                    4.0,
                    1.3,
                    c.accent.gamma_multiply((0.42 + 0.48 * lit) * appear),
                );
                if lit > 0.0 {
                    canvas.fill(
                        &circle(point, 2.2 * lit.sqrt(), 16),
                        &[],
                        &Paint::solid(mix(c.accent, WHITE, 0.35 * charge_now).gamma_multiply(lit)),
                    );
                }
            }
        }

        let rise = ease(t, CAPTION_START, CAPTION_VISIBLE);
        if rise > 0.0 {
            canvas.painter().text(
                pos2(center, layout.caption_top + 6.0 * (1.0 - rise)),
                Align2::CENTER_TOP,
                caption,
                FontId::proportional(CAPTION_SIZE),
                c.muted.gamma_multiply(rise * fade),
            );
        }
    }

    /// Fills steel with `paint`, then its accent charge and the glint over it.
    #[expect(clippy::too_many_arguments)]
    fn steel(
        &self,
        canvas: &mut Canvas,
        outline: &[Pos2],
        triangles: &[[usize; 3]],
        paint: Paint,
        opacity: f32,
        charge: f32,
        glint: Option<Paint>,
    ) {
        let c = self.colors;
        canvas.fill(
            outline,
            triangles,
            &paint.map(|color| color.gamma_multiply(opacity)),
        );
        let tint = opacity * charge * c.charge_depth;
        if tint > 0.0 {
            canvas.fill(
                outline,
                triangles,
                &paint.map(|color| c.charged(color).gamma_multiply(tint)),
            );
        }
        if let Some(glint) = glint {
            let shine = (0.66 - 0.30 * charge) * opacity;
            canvas.fill(
                outline,
                triangles,
                &glint.map(|color| color.gamma_multiply(shine)),
            );
        }
    }
}

/// The cursor's path: a soft arc from the left screen over the gap to the right one.
fn bend(travel: f32) -> Pos2 {
    let u = 1.0 - travel;
    pos2(
        u * u * START.x + 2.0 * u * travel * BEND.x + travel * travel * FOCUS.x,
        u * u * START.y + 2.0 * u * travel * BEND.y + travel * travel * FOCUS.y,
    )
}

fn circle(center: Pos2, radius: f32, segments: usize) -> Vec<Pos2> {
    (0..segments)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / segments as f32;
            center + vec2(angle.cos(), angle.sin()) * radius
        })
        .collect()
}
