//! World rectangles and normalized edge intervals.

use super::{LIMIT, Point, Size};
use crate::edge::{ScreenRect, Side};

pub(super) fn right(rect: ScreenRect) -> i64 {
    i64::from(rect.x) + i64::from(rect.width)
}
pub(super) fn bottom(rect: ScreenRect) -> i64 {
    i64::from(rect.y) + i64::from(rect.height)
}
pub(super) fn union(a: ScreenRect, b: ScreenRect) -> ScreenRect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    ScreenRect {
        x,
        y,
        width: (right(a).max(right(b)) - i64::from(x)) as u32,
        height: (bottom(a).max(bottom(b)) - i64::from(y)) as u32,
    }
}
pub(super) fn valid_world(rect: ScreenRect) -> bool {
    rect.validate().is_ok()
        && rect.x.abs_diff(0) <= LIMIT as u32
        && rect.y.abs_diff(0) <= LIMIT as u32
        && right(rect) <= i64::from(LIMIT)
        && bottom(rect) <= i64::from(LIMIT)
}
pub(super) fn at(
    native: ScreenRect,
    anchor: ScreenRect,
    origin: Point,
    size: Option<Size>,
) -> Option<ScreenRect> {
    let scale = size
        .map(|size| f64::from(size.width) / f64::from(anchor.width))
        .unwrap_or(1.0);
    if let Some(size) = size
        && u64::from(size.width) * u64::from(anchor.height)
            != u64::from(size.height) * u64::from(anchor.width)
    {
        return None;
    }
    let x =
        (f64::from(origin.x) + (f64::from(native.x) - f64::from(anchor.x)) * scale).round() as i32;
    let y =
        (f64::from(origin.y) + (f64::from(native.y) - f64::from(anchor.y)) * scale).round() as i32;
    let edge_x =
        (f64::from(origin.x) + (right(native) - i64::from(anchor.x)) as f64 * scale).round() as i32;
    let edge_y = (f64::from(origin.y) + (bottom(native) - i64::from(anchor.y)) as f64 * scale)
        .round() as i32;
    let rect = ScreenRect {
        x,
        y,
        width: (i64::from(edge_x) - i64::from(x)).max(0) as u32,
        height: (i64::from(edge_y) - i64::from(y)).max(0) as u32,
    };
    valid_world(rect).then_some(rect)
}

pub(super) fn touching_segment(a: ScreenRect, b: ScreenRect, side: Side) -> Option<(u16, u16)> {
    let touching = match side {
        Side::Left => i64::from(a.x) == right(b),
        Side::Right => right(a) == i64::from(b.x),
        Side::Top => i64::from(a.y) == bottom(b),
        Side::Bottom => bottom(a) == i64::from(b.y),
    };
    if !touching {
        return None;
    }
    let (origin, extent, start, end) = match side {
        Side::Left | Side::Right => (
            i64::from(a.y),
            a.height,
            i64::from(a.y.max(b.y)),
            bottom(a).min(bottom(b)),
        ),
        Side::Top | Side::Bottom => (
            i64::from(a.x),
            a.width,
            i64::from(a.x.max(b.x)),
            right(a).min(right(b)),
        ),
    };
    normalized_interval(origin, extent, start, end)
}

fn normalized_interval(origin: i64, extent: u32, start: i64, end: i64) -> Option<(u16, u16)> {
    if extent < 2 || start >= end {
        return None;
    }
    let normalize = |coordinate: i64| {
        (((coordinate - origin) * 65535 + (i64::from(extent) - 2)) / (i64::from(extent) - 1))
            .clamp(0, 65535) as u16
    };
    let start = normalize(start);
    let mut normalized_end = normalize(end);
    // MAX is inclusive in the native boundary protocol. A partial neighbor
    // ending at the source's last pixel must therefore stop below MAX.
    if normalized_end == u16::MAX && end < origin + i64::from(extent) {
        normalized_end = u16::MAX - 1;
    }
    let end = normalized_end;
    (start < end).then_some((start, end))
}
