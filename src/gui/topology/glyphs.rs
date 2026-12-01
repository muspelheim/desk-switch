//! Drawing primitives for computers and devices in the workspace graph.

use super::motion::{self, MouseWave, Phase};
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Stroke};

pub(in crate::gui) fn phone_glyph(
    painter: &egui::Painter,
    bounds: Rect,
    color: Color32,
    surface: Color32,
) {
    painter.rect_filled(bounds, 4, surface);
    painter.rect_filled(bounds.shrink(2.5), 2, color.gamma_multiply(0.07));
    painter.rect_stroke(
        bounds,
        4,
        Stroke::new(1.35, color),
        egui::StrokeKind::Inside,
    );
    let middle = bounds.center().x;
    painter.line_segment(
        [
            egui::pos2(middle - 2.0, bounds.top() + 3.5),
            egui::pos2(middle + 2.0, bounds.top() + 3.5),
        ],
        Stroke::new(1.2, color.gamma_multiply(0.65)),
    );
    painter.line_segment(
        [
            egui::pos2(middle - 2.5, bounds.bottom() - 3.5),
            egui::pos2(middle + 2.5, bounds.bottom() - 3.5),
        ],
        Stroke::new(1.3, color),
    );
}

pub(super) fn fitted_text(
    painter: &egui::Painter,
    rect: Rect,
    text: &str,
    size: f32,
    color: Color32,
) {
    let font = FontId::proportional(size);
    let mut label = text.to_owned();
    let mut galley = painter.layout_no_wrap(label.clone(), font.clone(), color);
    while galley.size().x > rect.width() && !label.is_empty() {
        label.pop();
        galley = painter.layout_no_wrap(format!("{label}…"), font.clone(), color);
    }
    painter.with_clip_rect(rect).galley(
        egui::pos2(
            rect.center().x - galley.size().x * 0.5,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
}

pub(super) fn computer(
    p: &egui::Painter,
    center: Pos2,
    platform: &str,
    scale: f32,
    colors: [Color32; 2],
    host: bool,
    phase: Option<Phase>,
) {
    let [color, bg] = colors;
    let pt = |x, y| center + egui::vec2(x, y) * scale;
    let stroke = Stroke::new(1.6 * scale, color);
    if platform == "macos" || platform == "linux" && !host {
        let screen = Rect::from_center_size(pt(0.0, -2.0), egui::vec2(66.0, 42.0) * scale);
        p.rect_filled(screen, 5, bg);
        p.rect_filled(screen.shrink(4.0 * scale), 2, color.gamma_multiply(0.09));
        p.rect_stroke(screen, 5, stroke, egui::StrokeKind::Inside);
        p.line_segment(
            [pt(-39.0, 23.0), pt(39.0, 23.0)],
            Stroke::new(3.0 * scale, color),
        );
        p.line_segment(
            [pt(-9.0, 24.0), pt(9.0, 24.0)],
            Stroke::new(2.0 * scale, bg),
        );
        if let Some(phase) = phase {
            let x = -23.0 + (phase.time / 4.0).fract() as f32 * 46.0;
            p.line_segment(
                [pt(x - 4.0, 11.0), pt(x + 4.0, 11.0)],
                Stroke::new(1.8 * scale, color.gamma_multiply(phase.opacity)),
            );
        }
    } else {
        let tower = Rect::from_center_size(center, egui::vec2(40.0, 57.0) * scale);
        p.rect_filled(tower.expand(4.0 * scale), 9, color.gamma_multiply(0.04));
        p.rect_filled(tower, 7, bg);
        p.rect_stroke(tower, 7, stroke, egui::StrokeKind::Inside);
        for y in [-17.0, -11.0, 16.0, 21.0] {
            p.line_segment(
                [pt(-10.0, y), pt(10.0, y)],
                Stroke::new(scale, color.gamma_multiply(0.45)),
            );
        }
        p.circle_filled(pt(0.0, 1.0), 2.7 * scale, color);
        if let Some(phase) = phase {
            p.circle_stroke(
                pt(0.0, 1.0),
                (5.3 + (phase.time * 1.8).sin() as f32 * 0.9) * scale,
                Stroke::new(scale, color.gamma_multiply(0.5 * phase.opacity)),
            );
        }
    }
}

pub(super) fn display(
    p: &egui::Painter,
    center: Pos2,
    scale: f32,
    color: Color32,
    bg: Color32,
    caption: &str,
    phase: Option<Phase>,
) {
    let screen = Rect::from_center_size(center, egui::vec2(122.0, 72.0) * scale);
    p.rect_filled(screen.expand(4.0 * scale), 9, color.gamma_multiply(0.05));
    p.rect_filled(screen, 7, bg);
    p.rect_stroke(
        screen,
        7,
        Stroke::new(1.5 * scale, color),
        egui::StrokeKind::Inside,
    );
    let inner = screen.shrink(5.0 * scale);
    p.rect_filled(inner, 3, Color32::from_rgb(27, 35, 83));
    let shift = phase
        .map(|p| (p.time * 2.0).sin() as f32 * 3.0 * scale * p.opacity)
        .unwrap_or(0.0);
    for (offset, tint) in [
        (0.0, Color32::from_rgb(45, 59, 126)),
        (16.0, Color32::from_rgb(63, 81, 154)),
    ] {
        let points: Vec<_> = (0..=24)
            .map(|i| {
                let x = i as f32 / 24.0;
                egui::pos2(
                    inner.left() + inner.width() * x,
                    inner.top()
                        + inner.height() * 0.44
                        + (x * 4.0 + offset * 0.1).sin() * 10.0 * scale
                        + offset * scale
                        + shift,
                )
            })
            .collect();
        let mut mesh = egui::Mesh::default();
        for point in &points {
            mesh.colored_vertex(*point, tint);
            mesh.colored_vertex(egui::pos2(point.x, inner.bottom()), tint);
        }
        for i in 0..24_u32 {
            let base = i * 2;
            mesh.add_triangle(base, base + 1, base + 2);
            mesh.add_triangle(base + 1, base + 3, base + 2);
        }
        p.with_clip_rect(inner).add(mesh);
    }
    if scale > 0.6 {
        fitted_text(
            p,
            inner,
            caption,
            12.0 * scale,
            Color32::from_rgb(225, 244, 252),
        );
    }
    p.line_segment(
        [
            center + egui::vec2(0.0, 36.0) * scale,
            center + egui::vec2(0.0, 44.0) * scale,
        ],
        Stroke::new(3.0 * scale, color),
    );
    p.line_segment(
        [
            center + egui::vec2(-19.0, 45.0) * scale,
            center + egui::vec2(19.0, 45.0) * scale,
        ],
        Stroke::new(3.0 * scale, color),
    );
}

pub(super) fn waveform(
    p: &egui::Painter,
    center: Pos2,
    scale: f32,
    color: Color32,
    time: f32,
    index: usize,
) {
    if index == 4 {
        let base = center - egui::vec2(0.0, 3.0 * scale);
        let interior = Rect::from_center_size(base, egui::vec2(4.0, 12.0) * scale);
        let painter = p.with_clip_rect(interior);
        for i in -2_i32..=2 {
            let width = (1.0 + (time * 8.0 + i as f32 * 1.3).sin().abs() * 1.8) * scale;
            let y = base.y + i as f32 * 2.2 * scale;
            painter.line_segment(
                [
                    egui::pos2(base.x - width * 0.5, y),
                    egui::pos2(base.x + width * 0.5, y),
                ],
                Stroke::new((0.6 * scale).max(0.7), color),
            );
        }
        return;
    }
    let base = center + egui::vec2(0.0, 2.0) * scale;
    for i in -2_i32..=2 {
        let height = (2.0 + (time * 8.0 + i as f32 * 1.3).sin().abs() * 4.0) * scale;
        let x = base.x + i as f32 * 2.5 * scale;
        p.line_segment(
            [
                egui::pos2(x, base.y - height * 0.5),
                egui::pos2(x, base.y + height * 0.5),
            ],
            Stroke::new(scale, color),
        );
    }
}

pub(super) fn keyboard(
    p: &egui::Painter,
    center: Pos2,
    scale: f32,
    colors: [Color32; 2],
    keys: &[f32; 66],
    phase: Option<Phase>,
) {
    let [color, bg] = colors;
    let bounds = Rect::from_center_size(center, egui::vec2(120.0, 48.0) * scale);
    p.rect_filled(bounds, 5, bg);
    p.rect_stroke(
        bounds,
        5,
        Stroke::new(1.4 * scale, color),
        egui::StrokeKind::Inside,
    );
    let sweep = phase.map(|phase| ((phase.time / 5.0).fract() as f32 * 14.0, phase.opacity));
    let mut bottom_x = -55.0;
    for (index, &lit) in keys.iter().enumerate() {
        let (x, y, width) = if index < 56 {
            (
                -55.0 + (index % 14) as f32 * 8.0,
                -18.0 + (index / 14) as f32 * 8.0,
                6.0,
            )
        } else {
            let width = if index == 59 { 32.0 } else { 6.0 };
            let x = bottom_x;
            bottom_x += width + 2.0;
            (x, 14.0, width)
        };
        let glow = sweep
            .map(|(s, opacity)| {
                let distance = (s - (index % 14) as f32 + 7.0).rem_euclid(14.0) - 7.0;
                (1.0 - distance.abs() / 1.2).clamp(0.0, 1.0) * opacity
            })
            .unwrap_or(0.0);
        let rect = Rect::from_min_size(
            center + egui::vec2(x, y) * scale,
            egui::vec2(width, 5.0) * scale,
        );
        if lit > 0.0 {
            p.rect_filled(rect.expand(scale), 1, color.gamma_multiply(0.22 * lit));
        }
        p.rect_filled(rect, 1, color.gamma_multiply(0.28 + 0.52 * glow));
        if lit > 0.0 {
            p.rect_filled(
                rect,
                1,
                Color32::from_rgb(219, 249, 255).gamma_multiply(lit),
            );
        }
    }
}

pub(super) fn mouse_motion(
    p: &egui::Painter,
    center: Pos2,
    scale: f32,
    color: Color32,
    wave: &MouseWave,
    feedback: &motion::Frame,
    phase: Option<Phase>,
) {
    for (index, x) in [-3.5, 3.5].into_iter().enumerate() {
        if feedback.buttons[index] > 0.0 {
            p.rect_filled(
                Rect::from_center_size(
                    center + egui::vec2(x, -6.0) * scale,
                    egui::vec2(4.0, 6.0) * scale,
                ),
                2,
                Color32::WHITE.gamma_multiply(feedback.buttons[index]),
            );
        }
    }
    let Some(phase) = phase else {
        return;
    };
    let wheel =
        center + egui::vec2(0.0, -7.0 + (phase.time * 1.5).sin() as f32 * phase.opacity) * scale;
    let wheel_color = Color32::from(
        egui::Rgba::from(color) * (1.0 - feedback.wheel) + egui::Rgba::WHITE * feedback.wheel,
    )
    .gamma_multiply(phase.opacity);
    p.line_segment(
        [
            wheel - egui::vec2(0.0, 1.7 * scale),
            wheel + egui::vec2(0.0, 1.7 * scale),
        ],
        Stroke::new(1.8 * scale, wheel_color),
    );
    if wave.opacity > 0.0 {
        for index in 0..3 {
            let progress = (phase.time * 0.7 + index as f64 / 3.0).fract() as f32;
            let distance = 16.0 + progress * 15.0;
            let opacity =
                wave.opacity * phase.opacity * (std::f32::consts::PI * progress).sin().powi(2);
            let points = (0..=12)
                .map(|i| {
                    let a = wave.angle - 0.55 + i as f32 / 12.0 * 1.1;
                    center + egui::vec2(a.cos(), a.sin()) * distance * scale
                })
                .collect();
            p.add(egui::Shape::line(
                points,
                Stroke::new(scale, color.gamma_multiply(0.85 * opacity)),
            ));
        }
    }
}
