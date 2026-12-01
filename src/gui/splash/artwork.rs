//! Draws the splash background, display outlines, and the traveling signal.

use super::{ease_out, smooth};
use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, Stroke, Vec2};
use std::f32::consts::TAU;

const ICE: Color32 = Color32::from_rgb(112, 220, 255);
const INDIGO: Color32 = Color32::from_rgb(115, 124, 255);

pub(super) fn backdrop(
    painter: &Painter,
    bounds: Rect,
    center: Pos2,
    scale: f32,
    time: f32,
    opacity: f32,
) {
    let mut field = Mesh::default();
    for (point, color) in [
        (bounds.left_top(), Color32::from_rgb(9, 15, 29)),
        (bounds.right_top(), Color32::from_rgb(21, 22, 50)),
        (bounds.right_bottom(), Color32::from_rgb(9, 12, 24)),
        (bounds.left_bottom(), Color32::from_rgb(10, 17, 34)),
    ] {
        field.colored_vertex(point, color.gamma_multiply(opacity));
    }
    field.add_triangle(0, 1, 2);
    field.add_triangle(0, 2, 3);
    painter.add(field);

    let build = ease_out(0.0, 0.65, time);
    let impact = smooth(0.62, 0.78, time) - smooth(0.78, 1.12, time);
    glow(
        painter,
        center - Vec2::new(102.0, 24.0) * scale,
        Vec2::new(330.0, 284.0) * scale,
        ICE.gamma_multiply((0.13 * build + 0.11 * impact) * opacity),
    );
    glow(
        painter,
        center + Vec2::new(119.0, 12.0) * scale,
        Vec2::new(362.0, 300.0) * scale,
        INDIGO.gamma_multiply((0.24 * build + 0.14 * impact) * opacity),
    );

    let grid = opacity * 0.25 * build;
    for row in -6..=6_i32 {
        for column in -11..=11_i32 {
            let distance = (row.abs() as f32 / 7.0).max(column.abs() as f32 / 12.0);
            let point = center + Vec2::new(column as f32 * 25.0, row as f32 * 25.0) * scale;
            painter.circle_filled(
                point,
                0.8 * scale,
                ICE.gamma_multiply(grid * (1.0 - distance).powi(2)),
            );
        }
    }
}

pub(super) fn handoff(painter: &Painter, center: Pos2, scale: f32, time: f32, opacity: f32) {
    let opening = ease_out(0.0, 0.64, time);
    let pulse = smooth(0.17, 1.02, time);
    let flash = smooth(0.62, 0.78, time) - smooth(0.78, 1.12, time);
    for (side, tint) in [(-1.0, ICE), (1.0, INDIGO)] {
        let x = side * (153.0 + 69.0 * (1.0 - opening));
        let y = side * -30.0;
        let panel = Rect::from_center_size(
            center + Vec2::new(x, y) * scale,
            Vec2::new(197.0, 132.0) * scale,
        );
        let brightness = opacity
            * opening
            * if side < 0.0 {
                0.28 - 0.11 * pulse
            } else {
                0.13 + 0.34 * pulse + 0.21 * flash
            };
        painter.rect_filled(panel, 15, tint.gamma_multiply(brightness * 0.14));
        painter.rect_stroke(
            panel,
            15,
            Stroke::new(1.0, tint.gamma_multiply(brightness)),
            egui::StrokeKind::Inside,
        );
        let led = panel.left_bottom() + Vec2::new(12.0, -12.0) * scale;
        painter.circle_filled(led, 2.0 * scale, tint.gamma_multiply(brightness));
    }

    for (offset, radius_x) in [(0.65, 155.0), (0.73, 220.0)] {
        let spread = smooth(offset, 1.16, time);
        let intensity = smooth(offset, offset + 0.11, time) * (1.0 - spread);
        if intensity > 0.0 {
            let center = center + Vec2::new(104.0, -21.0) * scale;
            let points = (0..=46)
                .map(|step| {
                    let angle = TAU * step as f32 / 46.0;
                    let position = Vec2::new(angle.cos() * radius_x, angle.sin() * radius_x * 0.57);
                    center + position * (0.42 + 0.58 * spread) * scale
                })
                .collect();
            painter.add(egui::Shape::line(
                points,
                Stroke::new(0.9, ICE.gamma_multiply(0.36 * intensity * opacity)),
            ));
        }
    }
}

pub(super) fn signal(painter: &Painter, center: Pos2, scale: f32, time: f32, opacity: f32) {
    let travel = smooth(0.14, 0.98, time);
    let energy = smooth(0.15, 0.32, time) * (1.0 - smooth(0.87, 1.08, time)) * opacity;
    if energy <= 0.0 {
        return;
    }
    let route = |fraction: f32| {
        let x = -299.0 + 598.0 * fraction;
        let y = 42.0 - 67.0 * smooth(0.20, 0.86, fraction);
        center + Vec2::new(x, y) * scale
    };
    let head = route(travel);
    for tail in (1..=15).rev() {
        let distance = (tail - 1) as f32 / 15.0;
        let strength = energy * (1.0 - distance).powi(2);
        let start = (travel - tail as f32 * 0.016).max(0.0);
        let end = (travel - (tail - 1) as f32 * 0.016).max(0.0);
        painter.line_segment(
            [route(start), route(end)],
            Stroke::new(7.0 * scale, ICE.gamma_multiply(strength * 0.15)),
        );
        painter.line_segment(
            [route(start), route(end)],
            Stroke::new(1.7 * scale, ICE.gamma_multiply(strength * 0.9)),
        );
    }
    glow(
        painter,
        head,
        Vec2::new(59.0, 22.0) * scale,
        ICE.gamma_multiply(energy * 0.60),
    );
    painter.circle_filled(head, 3.2 * scale, Color32::WHITE.gamma_multiply(energy));
    for index in 0..13_i32 {
        let phase = (travel * 2.5 + index as f32 * 0.19).fract();
        let variation = ((index * 17 % 11) - 5) as f32;
        let point = head
            + Vec2::new(
                -phase * (38.0 + index as f32 * 9.0),
                variation * phase * 7.0,
            ) * scale;
        painter.circle_filled(
            point,
            (1.8 - phase) * scale,
            ICE.gamma_multiply(energy * (1.0 - phase) * 0.72),
        );
    }
}

/// Paints a soft ellipse with a small mesh and a transparent perimeter.
pub(super) fn glow(painter: &Painter, center: Pos2, radius: Vec2, color: Color32) {
    const SEGMENTS: u32 = 36;
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for (scale, fade) in [(0.48, 0.42), (1.0, 0.0)] {
        for step in 0..SEGMENTS {
            let angle = TAU * step as f32 / SEGMENTS as f32;
            let offset = Vec2::new(angle.cos() * radius.x, angle.sin() * radius.y) * scale;
            mesh.colored_vertex(center + offset, color.gamma_multiply(fade));
        }
    }
    for index in 0..SEGMENTS {
        let a = 1 + index;
        let b = 1 + (index + 1) % SEGMENTS;
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + SEGMENTS, b);
        mesh.add_triangle(b, a + SEGMENTS, b + SEGMENTS);
    }
    painter.add(mesh);
}
