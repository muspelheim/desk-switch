//! Route curves, direction markers and pulses for the workspace graph.

use super::motion::Phase;
use eframe::egui::{self, Color32, Pos2, Stroke, Vec2};

fn point(points: [Pos2; 4], t: f32) -> Pos2 {
    let a = 1.0 - t;
    (points[0].to_vec2() * a.powi(3)
        + points[1].to_vec2() * (3.0 * a * a * t)
        + points[2].to_vec2() * (3.0 * a * t * t)
        + points[3].to_vec2() * t.powi(3))
    .to_pos2()
}

pub(super) fn cable(
    painter: &egui::Painter,
    endpoints: [Pos2; 2],
    color: Color32,
    phase: Option<Phase>,
    receiving: bool,
    compact: bool,
    index: usize,
) {
    let [start, end] = endpoints;
    let bend = (end.y - start.y).abs() * 0.52;
    let sign = if end.y >= start.y { 1.0 } else { -1.0 };
    let points = [
        start,
        start + egui::vec2(0.0, bend * sign),
        end - egui::vec2(0.0, bend * sign),
        end,
    ];
    let path: Vec<_> = (0..=32).map(|i| point(points, i as f32 / 32.0)).collect();
    painter.add(egui::Shape::line(
        path.clone(),
        Stroke::new(if compact { 2.8 } else { 5.0 }, color.gamma_multiply(0.05)),
    ));
    if receiving {
        for segment in path
            .windows(2)
            .enumerate()
            .filter(|(i, _)| i % 3 != 0)
            .map(|(_, s)| s)
        {
            painter.line_segment(
                [segment[0], segment[1]],
                Stroke::new(if compact { 0.7 } else { 1.1 }, color.gamma_multiply(0.5)),
            );
        }
    } else {
        painter.add(egui::Shape::line(
            path,
            Stroke::new(if compact { 1.0 } else { 1.5 }, color.gamma_multiply(0.7)),
        ));
    }
    let arrow_t = if receiving { 0.64 } else { 0.61 };
    arrow(
        painter,
        point(points, arrow_t),
        point(points, arrow_t + 0.035) - point(points, arrow_t),
        color,
        if compact { 2.4 } else { 3.6 },
    );
    for endpoint in [start, end] {
        painter.circle_filled(endpoint, if compact { 1.7 } else { 2.5 }, color);
    }
    if let Some(phase) = phase {
        // Both segments carry a slow continuous stream. The receiving segment
        // follows the source segment in the same host -> device -> peer direction.
        let t = (phase.time / 3.8 - index as f64 * 0.06 - if receiving { 0.5 } else { 0.0 })
            .rem_euclid(1.0) as f32;
        let head = point(points, t);
        let trail_start = (t - 0.10).max(0.0);
        let trail = (0..=8)
            .map(|i| point(points, trail_start + (t - trail_start) * i as f32 / 8.0))
            .collect();
        if t > 0.0001 {
            painter.add(egui::Shape::line(
                trail,
                Stroke::new(
                    if compact { 1.8 } else { 2.5 },
                    color.gamma_multiply(phase.opacity),
                ),
            ));
        }
        arrow(
            painter,
            head,
            point(points, (t + 0.015).min(1.0)) - point(points, (t - 0.015).max(0.0)),
            if painter.ctx().theme() == egui::Theme::Dark {
                Color32::WHITE.gamma_multiply(phase.opacity)
            } else {
                color.gamma_multiply(phase.opacity)
            },
            if compact { 2.2 } else { 3.4 },
        );
    }
}

fn arrow(p: &egui::Painter, tip: Pos2, direction: Vec2, color: Color32, size: f32) {
    if direction.length_sq() < 0.00001 {
        return;
    }
    let d = direction.normalized();
    let n = egui::vec2(-d.y, d.x);
    p.add(egui::Shape::convex_polygon(
        vec![
            tip + d * size,
            tip - d * size + n * size * 0.65,
            tip - d * size - n * size * 0.65,
        ],
        color,
        Stroke::NONE,
    ));
}
