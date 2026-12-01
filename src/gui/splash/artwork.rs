//! Draws the splash background and tracks the pointer across the two workstations.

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

    let build = 0.56 + 0.44 * ease_out(0.0, 0.65, time);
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

pub(super) fn handoff(painter: &Painter, stage: Rect, scale: f32, time: f32, opacity: f32) {
    // These anchors sit on the two displays in the workstation illustration.
    let anchor = |x, y| stage.min + Vec2::new(stage.width() * x, stage.height() * y);
    let source = anchor(0.31, 0.46);
    let target = anchor(0.74, 0.46);
    let travel = smooth(0.18, 0.89, time);
    let route = |fraction: f32| {
        source.lerp(target, fraction)
            - Vec2::Y * (fraction * std::f32::consts::PI).sin() * 27.0 * scale
    };
    let head = route(travel);

    let activation = smooth(0.72, 0.88, time) * (1.0 - smooth(0.91, 1.14, time));
    let radius = (20.0 + 37.0 * smooth(0.74, 1.09, time)) * scale;
    painter.circle_stroke(
        target,
        radius,
        Stroke::new(1.3 * scale, ICE.gamma_multiply(0.56 * activation * opacity)),
    );
    glow(
        painter,
        target,
        Vec2::new(74.0, 57.0) * scale,
        INDIGO.gamma_multiply(0.51 * activation * opacity),
    );

    let energy = smooth(0.18, 0.32, time) * (1.0 - smooth(0.84, 1.03, time)) * opacity;
    if energy > 0.0 {
        for tail in (1..=15).rev() {
            let distance = (tail - 1) as f32 / 15.0;
            let strength = energy * (1.0 - distance).powi(2);
            let start = (travel - tail as f32 * 0.014).max(0.0);
            let end = (travel - (tail - 1) as f32 * 0.014).max(0.0);
            let segment = [route(start), route(end)];
            painter.line_segment(
                segment,
                Stroke::new(9.0 * scale, ICE.gamma_multiply(strength * 0.17)),
            );
            painter.line_segment(
                segment,
                Stroke::new(2.0 * scale, ICE.gamma_multiply(strength)),
            );
        }
        glow(
            painter,
            head,
            Vec2::new(47.0, 27.0) * scale,
            ICE.gamma_multiply(energy * 0.69),
        );
    }

    painter.add(egui::Shape::convex_polygon(
        [Vec2::ZERO, Vec2::new(4.0, 20.0), Vec2::new(16.0, 11.0)]
            .map(|point| head + point * scale)
            .to_vec(),
        Color32::from_rgb(240, 248, 255).gamma_multiply(opacity),
        Stroke::new(
            1.0 * scale,
            Color32::from_rgb(12, 21, 43).gamma_multiply(opacity),
        ),
    ));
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
