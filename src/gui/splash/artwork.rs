//! Draws the splash background and tracks the pointer across the two workstations.

use super::{ease_out, smooth};
use eframe::egui::{self, Color32, Mesh, Painter, Pos2, Rect, Stroke, TextureId, Vec2};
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
    dark: bool,
) {
    let mut field = Mesh::default();
    let colors = if dark {
        [(9, 15, 29), (21, 22, 50), (9, 12, 24), (10, 17, 34)]
    } else {
        [
            (252, 253, 255),
            (226, 232, 252),
            (239, 242, 250),
            (249, 251, 255),
        ]
    };
    for (point, (red, green, blue)) in [
        bounds.left_top(),
        bounds.right_top(),
        bounds.right_bottom(),
        bounds.left_bottom(),
    ]
    .into_iter()
    .zip(colors)
    {
        let color = Color32::from_rgb(red, green, blue);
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

pub(super) fn handoff(
    painter: &Painter,
    stage: Rect,
    window: TextureId,
    scale: f32,
    time: f32,
    opacity: f32,
    dark: bool,
) {
    let accent = if dark {
        ICE
    } else {
        Color32::from_rgb(55, 96, 182)
    };
    // These anchors sit on the two displays in the workstation illustration.
    let anchor = |x, y| stage.min + Vec2::new(stage.width() * x, stage.height() * y);
    let source = anchor(0.25, 0.43);
    let target = anchor(0.735, 0.43);
    let travel = smooth(0.22, 1.04, time);
    let route = |fraction: f32| {
        source.lerp(target, fraction)
            - Vec2::Y * (fraction * std::f32::consts::PI).sin() * 49.0 * scale
    };
    let head = route(travel);

    let release = smooth(0.22, 0.63, time);
    let receive = ease_out(0.92, 1.28, time);
    let pulse = smooth(0.91, 1.02, time) * (1.0 - smooth(1.08, 1.41, time));
    let source_extent = ((156.0 - 41.0 * release) * scale).min(stage.width() * 0.29);
    let target_extent = ((59.0 + 105.0 * receive + 14.0 * pulse) * scale).min(stage.width() * 0.31);
    let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
    painter.image(
        window,
        Rect::from_center_size(
            source + Vec2::Y * (9.0 * release * scale),
            Vec2::new(source_extent, source_extent * 0.52),
        ),
        uv,
        Color32::WHITE.gamma_multiply((0.93 - 0.69 * release) * opacity),
    );
    if receive > 0.0 {
        glow(
            painter,
            target,
            Vec2::new(132.0, 77.0) * scale,
            accent.gamma_multiply((0.16 * receive + 0.4 * pulse) * opacity),
        );
        let radius = (23.0 + 67.0 * smooth(0.94, 1.38, time)) * scale;
        painter.circle_stroke(
            target,
            radius,
            Stroke::new(2.0 * scale, accent.gamma_multiply(0.68 * pulse * opacity)),
        );
        painter.image(
            window,
            Rect::from_center_size(target, Vec2::new(target_extent, target_extent * 0.52)),
            uv,
            Color32::WHITE.gamma_multiply(0.98 * receive * opacity),
        );
    }

    let energy = smooth(0.22, 0.38, time) * (1.0 - smooth(0.96, 1.19, time)) * opacity;
    if energy > 0.0 {
        for tail in (1..=15).rev() {
            let distance = (tail - 1) as f32 / 15.0;
            let strength = energy * (1.0 - distance).powi(2);
            let start = (travel - tail as f32 * 0.023).max(0.0);
            let end = (travel - (tail - 1) as f32 * 0.023).max(0.0);
            let segment = [route(start), route(end)];
            painter.line_segment(
                segment,
                Stroke::new(12.0 * scale, accent.gamma_multiply(strength * 0.25)),
            );
            painter.line_segment(
                segment,
                Stroke::new(2.5 * scale, accent.gamma_multiply(strength)),
            );
        }
        glow(
            painter,
            head,
            Vec2::new(47.0, 27.0) * scale,
            accent.gamma_multiply(energy * 0.69),
        );
    }

    let pointer_scale = (1.28 + 0.53 * energy + 0.17 * pulse) * scale;
    painter.add(egui::Shape::convex_polygon(
        [Vec2::ZERO, Vec2::new(5.0, 23.0), Vec2::new(19.0, 13.0)]
            .map(|point| head + point * pointer_scale)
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
