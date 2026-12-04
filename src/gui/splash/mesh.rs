//! Vertex-coloured meshes for the launch scene: linear gradients that keep every colour stop,
//! shading by any colour function, soft glows and edges feathered over one physical pixel.

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Vec2, pos2, vec2};
use std::f32::consts::TAU;

/// Most stops a [`Paint`] keeps.
const STOPS: usize = 6;

/// A solid colour or a linear gradient through up to six stops, clamped at its ends.
#[derive(Clone, Copy)]
pub(super) struct Paint {
    origin: Pos2,
    /// The gradient direction divided by its squared length, so that `(p - origin) · axis`
    /// runs from 0 at the first point to 1 at the second; zero for a solid colour.
    axis: Vec2,
    stops: [(f32, Color32); STOPS],
    count: usize,
}

impl Paint {
    pub(super) fn solid(color: Color32) -> Self {
        Self {
            origin: Pos2::ZERO,
            axis: Vec2::ZERO,
            stops: [(0.0, color); STOPS],
            count: 1,
        }
    }

    pub(super) fn linear(from: Pos2, to: Pos2, stops: &[(f32, Color32)]) -> Self {
        let direction = to - from;
        let length = direction.length_sq();
        let mut paint = Self::solid(stops[0].1);
        if length > f32::EPSILON {
            paint.origin = from;
            paint.axis = direction / length;
            paint.count = stops.len().min(STOPS);
            paint.stops[..paint.count].copy_from_slice(&stops[..paint.count]);
        }
        paint
    }

    /// The same paint with every stop passed through `f`, for opacity and tints.
    pub(super) fn map(mut self, f: impl Fn(Color32) -> Color32) -> Self {
        for stop in &mut self.stops[..self.count] {
            stop.1 = f(stop.1);
        }
        self
    }

    fn param(&self, point: Pos2) -> f32 {
        (point - self.origin).dot(self.axis)
    }

    pub(super) fn at(&self, point: Pos2) -> Color32 {
        let stops = &self.stops[..self.count];
        if self.count == 1 {
            return stops[0].1;
        }
        let t = self.param(point);
        if t <= stops[0].0 {
            return stops[0].1;
        }
        for pair in stops.windows(2) {
            let ((from, a), (to, b)) = (pair[0], pair[1]);
            if t <= to {
                return mix(a, b, (t - from) / (to - from).max(f32::EPSILON));
            }
        }
        stops[self.count - 1].1
    }

    /// The parameters strictly inside `(low, high)` at which the gradient changes slope.
    fn cuts(&self, low: f32, high: f32) -> impl Iterator<Item = f32> + '_ {
        self.stops[..self.count]
            .iter()
            .map(|stop| stop.0)
            .filter(move |&t| self.count > 1 && t > low && t < high)
    }
}

/// Mixes two colours, each channel straight between them (premultiplied colours mix correctly).
pub(super) fn mix(from: Color32, to: Color32, fraction: f32) -> Color32 {
    let f = fraction.clamp(0.0, 1.0);
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * f).round() as u8;
    Color32::from_rgba_premultiplied(
        channel(from.r(), to.r()),
        channel(from.g(), to.g()),
        channel(from.b(), to.b()),
        channel(from.a(), to.a()),
    )
}

/// Collects the scene's triangles into meshes, one per part of the scene.
///
/// Each part is clipped to its own bounds. Egui then keeps the parts apart instead of joining
/// everything into one window-sized mesh, and the software renderer only redraws the parts that
/// changed since the last frame, each over its own area.
pub(super) struct Canvas<'a> {
    painter: &'a Painter,
    mesh: Mesh,
    /// One physical pixel in points: the width of every feathered edge.
    pub(super) pixel: f32,
}

impl<'a> Canvas<'a> {
    pub(super) fn new(painter: &'a Painter, pixel: f32) -> Self {
        Self {
            painter,
            mesh: Mesh::default(),
            pixel,
        }
    }

    /// Adds an egui shape above everything drawn so far.
    pub(super) fn shape(&mut self, shape: impl Into<Shape>) {
        self.split();
        let shape = shape.into();
        self.add(shape.visual_bounding_rect(), shape);
    }

    pub(super) fn painter(&mut self) -> &Painter {
        self.split();
        self.painter
    }

    /// Ends the current part: what follows is drawn above it as a part of its own.
    pub(super) fn split(&mut self) {
        if !self.mesh.is_empty() {
            let mesh = std::mem::take(&mut self.mesh);
            self.add(mesh.calc_bounds(), Shape::mesh(mesh));
        }
    }

    fn add(&self, bounds: Rect, shape: Shape) {
        let clip = bounds
            .expand(2.0 * self.pixel)
            .intersect(self.painter.clip_rect());
        if clip.is_positive() {
            self.painter.with_clip_rect(clip).add(shape);
        }
    }

    fn vertex(&mut self, point: Pos2, color: Color32) -> u32 {
        let index = self.mesh.vertices.len() as u32;
        self.mesh.colored_vertex(point, color);
        index
    }

    fn fan(&mut self, points: &[Pos2], color: impl Fn(Pos2) -> Color32) {
        if points.len() < 3 {
            return;
        }
        let first = self.vertex(points[0], color(points[0]));
        let mut previous = self.vertex(points[1], color(points[1]));
        for &point in &points[2..] {
            let next = self.vertex(point, color(point));
            self.mesh.add_triangle(first, previous, next);
            previous = next;
        }
    }

    /// Fills a convex polygon, sliced along the gradient's stops so that every stop shows exactly.
    fn convex(&mut self, points: &[Pos2], paint: &Paint) {
        let params = points.iter().map(|&p| paint.param(p));
        let (low, high) = params.fold((f32::MAX, f32::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)));
        let mut rest = points.to_vec();
        for cut in paint.cuts(low, high) {
            let (below, above) = split(&rest, |p| paint.param(p) - cut);
            self.fan(&below, |p| paint.at(p));
            rest = above;
        }
        self.fan(&rest, |p| paint.at(p));
    }

    /// Fills a closed outline with `paint`, feathering its edge.
    ///
    /// Convex outlines need no `triangles`; others list theirs as indices into the outline.
    pub(super) fn fill(&mut self, outline: &[Pos2], triangles: &[[usize; 3]], paint: &Paint) {
        if triangles.is_empty() {
            self.convex(outline, paint);
        } else {
            for triangle in triangles {
                self.convex(&triangle.map(|index| outline[index]), paint);
            }
        }
        self.feather(outline, |p| paint.at(p), false);
    }

    /// Fills a convex outline with a colour that varies across it, from `center` outward in `rings`.
    pub(super) fn shade(
        &mut self,
        outline: &[Pos2],
        center: Pos2,
        rings: usize,
        color: impl Fn(Pos2) -> Color32,
    ) {
        let ring = |step: usize| {
            let scale = step as f32 / rings as f32;
            outline
                .iter()
                .map(|&p| center + (p - center) * scale)
                .collect::<Vec<_>>()
        };
        let middle = self.vertex(center, color(center));
        let mut inner = ring(1);
        let count = outline.len() as u32;
        let first = self.mesh.vertices.len() as u32;
        for &p in &inner {
            self.vertex(p, color(p));
        }
        for index in 0..count {
            self.mesh
                .add_triangle(middle, first + index, first + (index + 1) % count);
        }
        let mut previous = first;
        for step in 2..=rings {
            let outer = ring(step);
            let start = self.mesh.vertices.len() as u32;
            for &p in &outer {
                self.vertex(p, color(p));
            }
            for index in 0..count {
                let next = (index + 1) % count;
                self.mesh
                    .add_triangle(previous + index, start + index, start + next);
                self.mesh
                    .add_triangle(previous + index, start + next, previous + next);
            }
            previous = start;
            inner = outer;
        }
        self.feather(&inner, &color, false);
    }

    /// Fills the band between two closed outlines of the same length, such as a bezel around its glass.
    pub(super) fn ring(&mut self, outer: &[Pos2], inner: &[Pos2], paint: &Paint) {
        let count = outer.len().min(inner.len());
        for index in 0..count {
            let next = (index + 1) % count;
            self.convex(
                &[outer[index], outer[next], inner[next], inner[index]],
                paint,
            );
        }
        self.feather(outer, |p| paint.at(p), false);
        self.feather(inner, |p| paint.at(p), true);
    }

    /// Fades a closed outline to transparent over one pixel, outward or into the shape.
    fn feather(&mut self, outline: &[Pos2], color: impl Fn(Pos2) -> Color32, inward: bool) {
        let count = outline.len();
        if count < 3 {
            return;
        }
        let area = (0..count).fold(0.0, |sum, index| {
            let (a, b) = (outline[index], outline[(index + 1) % count]);
            sum + a.x * b.y - b.x * a.y
        });
        let sign = if (area > 0.0) != inward { 1.0 } else { -1.0 };
        let normal = |a: Pos2, b: Pos2| {
            let edge = unit(b - a);
            vec2(edge.y, -edge.x) * sign
        };
        let first = self.mesh.vertices.len() as u32;
        for index in 0..count {
            let point = outline[index];
            let before = normal(outline[(index + count - 1) % count], point);
            let after = normal(point, outline[(index + 1) % count]);
            let miter = (before + after) / (1.0 + before.dot(after)).max(0.25);
            self.vertex(point, color(point));
            self.vertex(point + miter * self.pixel, Color32::TRANSPARENT);
        }
        for index in 0..count as u32 {
            let next = (index + 1) % count as u32;
            let (a, b) = (first + 2 * index, first + 2 * next);
            self.mesh.add_triangle(a, a + 1, b + 1);
            self.mesh.add_triangle(a, b + 1, b);
        }
    }

    /// A soft elliptical light: the stops run from the center (0) to the rim (1).
    pub(super) fn glow(&mut self, center: Pos2, radii: Vec2, stops: &[(f32, Color32)]) {
        if radii.x <= 0.0 || radii.y <= 0.0 || stops.iter().all(|stop| stop.1.a() == 0) {
            return;
        }
        let segments = (radii.max_elem() * 0.5).clamp(24.0, 72.0) as u32;
        let rings = stops
            .iter()
            .map(|&(t, color)| (center, radii * t, color))
            .collect::<Vec<_>>();
        self.rings(segments, &rings);
    }

    /// Concentric ellipses joined into bands, each ring with its own center, radii and colour.
    fn rings(&mut self, segments: u32, rings: &[(Pos2, Vec2, Color32)]) {
        let mut previous: Option<u32> = None;
        for &(center, radii, color) in rings {
            let start = self.mesh.vertices.len() as u32;
            if radii.max_elem() <= 0.0 {
                self.vertex(center, color);
                previous = Some(start);
                continue;
            }
            for step in 0..segments {
                let angle = TAU * step as f32 / segments as f32;
                self.vertex(
                    center + vec2(angle.cos() * radii.x, angle.sin() * radii.y),
                    color,
                );
            }
            if let Some(inner) = previous {
                for step in 0..segments {
                    let next = (step + 1) % segments;
                    if start - inner == 1 {
                        self.mesh.add_triangle(inner, start + step, start + next);
                    } else {
                        self.mesh
                            .add_triangle(inner + step, start + step, start + next);
                        self.mesh
                            .add_triangle(inner + step, start + next, inner + next);
                    }
                }
            }
            previous = Some(start);
        }
    }

    /// A ring of light drawn as a soft line around an ellipse.
    pub(super) fn halo_line(&mut self, center: Pos2, radius: f32, width: f32, color: Color32) {
        let soft = self.pixel;
        let segments = (radius * 0.6).clamp(32.0, 120.0) as u32;
        let ring = |r: f32, color| (center, Vec2::splat(r.max(0.0)), color);
        let inner = radius - width * 0.5;
        let outer = radius + width * 0.5;
        if inner - soft <= 0.0 {
            return;
        }
        self.rings(
            segments,
            &[
                ring(inner - soft, Color32::TRANSPARENT),
                ring(inner, color),
                ring(outer, color),
                ring(outer + soft, Color32::TRANSPARENT),
            ],
        );
    }

    /// A soft strip along `spine`: each point has a half width and a colour, both edges transparent.
    pub(super) fn ribbon(&mut self, spine: &[(Pos2, f32, Color32)]) {
        if spine.len() < 2 {
            return;
        }
        let first = self.mesh.vertices.len() as u32;
        for (index, &(point, half, color)) in spine.iter().enumerate() {
            let before = spine[index.saturating_sub(1)].0;
            let after = spine[(index + 1).min(spine.len() - 1)].0;
            let along = unit(after - before);
            let across = vec2(-along.y, along.x) * (half + self.pixel);
            self.vertex(point - across, Color32::TRANSPARENT);
            self.vertex(point, color);
            self.vertex(point + across, Color32::TRANSPARENT);
        }
        for index in 0..spine.len() as u32 - 1 {
            let (a, b) = (first + 3 * index, first + 3 * (index + 1));
            for side in 0..2 {
                self.mesh.add_triangle(a + side, b + side, b + side + 1);
                self.mesh.add_triangle(a + side, b + side + 1, a + side + 1);
            }
        }
    }

    /// Covers `bounds` with `color`, leaving a round opening at `focus` whose edge fades over the
    /// outer `1 - clear` share of `hole`.
    ///
    /// Only the faded edge varies in colour. Plain rectangles fill everything beyond the square
    /// around the opening, which the renderer fills fastest.
    pub(super) fn backdrop(
        &mut self,
        bounds: Rect,
        focus: Pos2,
        hole: f32,
        clear: f32,
        color: Color32,
    ) {
        let outer = bounds.expand(2.0);
        let square = Rect::from_center_size(focus, Vec2::splat(2.0 * hole)).intersect(outer);
        for rect in [
            Rect::from_min_max(outer.min, pos2(outer.max.x, square.min.y)),
            Rect::from_min_max(pos2(outer.min.x, square.max.y), outer.max),
            Rect::from_min_max(
                pos2(outer.min.x, square.min.y),
                pos2(square.min.x, square.max.y),
            ),
            Rect::from_min_max(
                pos2(square.max.x, square.min.y),
                pos2(outer.max.x, square.max.y),
            ),
        ] {
            if rect.is_positive() {
                self.mesh.add_colored_rect(rect, color);
            }
        }
        // The faded edge, then the plain corners between the opening and its square.
        const SEGMENTS: u32 = 96;
        let start = self.mesh.vertices.len() as u32;
        for ring in 0..3 {
            for step in 0..SEGMENTS {
                let angle = TAU * step as f32 / SEGMENTS as f32;
                let direction = vec2(angle.cos(), angle.sin());
                let (radius, shade) = match ring {
                    0 => (hole * clear, Color32::TRANSPARENT),
                    1 => (hole, color),
                    _ => (hole / direction.x.abs().max(direction.y.abs()), color),
                };
                self.vertex(focus + direction * radius, shade);
            }
        }
        for ring in 0..2 {
            let (inner, outer) = (start + ring * SEGMENTS, start + (ring + 1) * SEGMENTS);
            for step in 0..SEGMENTS {
                let next = (step + 1) % SEGMENTS;
                self.mesh
                    .add_triangle(inner + step, outer + step, outer + next);
                self.mesh
                    .add_triangle(inner + step, outer + next, inner + next);
            }
        }
    }
}

impl Drop for Canvas<'_> {
    fn drop(&mut self) {
        self.split();
    }
}

/// The direction of `v`, or zero for a zero vector.
fn unit(v: Vec2) -> Vec2 {
    let length = v.length();
    if length > 1e-6 {
        v / length
    } else {
        Vec2::ZERO
    }
}

/// Splits a convex polygon where `side` changes sign; both halves share the cut points exactly.
fn split(points: &[Pos2], side: impl Fn(Pos2) -> f32) -> (Vec<Pos2>, Vec<Pos2>) {
    let (mut below, mut above) = (Vec::new(), Vec::new());
    let count = points.len();
    for index in 0..count {
        let (a, b) = (points[index], points[(index + 1) % count]);
        let (da, db) = (side(a), side(b));
        if da <= 0.0 {
            below.push(a);
        }
        if da >= 0.0 {
            above.push(a);
        }
        if (da < 0.0 && db > 0.0) || (da > 0.0 && db < 0.0) {
            let cut = a + (b - a) * (da / (da - db));
            below.push(cut);
            above.push(cut);
        }
    }
    (below, above)
}

/// The outline of a rounded rectangle, clockwise from the top of its top-right corner.
///
/// Every corner has `corner` segments and the sides `sides` (across, down) pieces, so two
/// outlines made with the same counts pair up point by point.
pub(super) fn rounded_rect(rect: Rect, radius: f32, corner: usize, sides: [usize; 2]) -> Vec<Pos2> {
    let r = radius
        .min(rect.width() * 0.5)
        .min(rect.height() * 0.5)
        .max(0.0);
    let corners = [
        (pos2(rect.max.x - r, rect.min.y + r), -0.25),
        (pos2(rect.max.x - r, rect.max.y - r), 0.0),
        (pos2(rect.min.x + r, rect.max.y - r), 0.25),
        (pos2(rect.min.x + r, rect.min.y + r), 0.5),
    ];
    let at = |center: Pos2, turn: f32| {
        let angle = turn * TAU;
        center + vec2(angle.cos(), angle.sin()) * r
    };
    let mut points = Vec::with_capacity(4 * (corner + sides[0] + sides[1]));
    for (index, &(center, start)) in corners.iter().enumerate() {
        for step in 0..=corner {
            points.push(at(center, start + 0.25 * step as f32 / corner as f32));
        }
        let from = *points.last().unwrap();
        let (next, next_start) = corners[(index + 1) % 4];
        let to = at(next, next_start);
        let pieces = if index % 2 == 0 { sides[1] } else { sides[0] };
        for piece in 1..pieces {
            points.push(from.lerp(to, piece as f32 / pieces as f32));
        }
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gradient_slices_keep_every_stop_and_share_their_edges() {
        let paint = Paint::linear(
            pos2(0.0, 0.0),
            pos2(10.0, 0.0),
            &[
                (0.0, Color32::BLACK),
                (0.3, Color32::WHITE),
                (1.0, Color32::BLACK),
            ],
        );
        assert_eq!(paint.at(pos2(3.0, 5.0)), Color32::WHITE);
        let square = [
            pos2(0.0, 0.0),
            pos2(10.0, 0.0),
            pos2(10.0, 10.0),
            pos2(0.0, 10.0),
        ];
        let (below, above) = split(&square, |p| paint.param(p) - 0.3);
        assert!(below.iter().all(|p| p.x <= 3.0 + 1e-4));
        assert!(above.iter().all(|p| p.x >= 3.0 - 1e-4));
        assert_eq!(below.iter().filter(|p| above.contains(p)).count(), 2);
    }

    #[test]
    fn matching_outlines_pair_up_point_by_point() {
        let outer = rounded_rect(
            Rect::from_min_size(Pos2::ZERO, vec2(100.0, 60.0)),
            8.0,
            6,
            [9, 5],
        );
        let inner = rounded_rect(
            Rect::from_min_max(pos2(3.0, 3.0), pos2(97.0, 55.0)),
            5.0,
            6,
            [9, 5],
        );
        assert_eq!(outer.len(), inner.len());
        for (a, b) in outer.iter().zip(&inner) {
            assert!(a.distance(*b) < 6.0);
        }
    }
}
