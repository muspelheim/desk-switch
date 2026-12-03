//! Work areas advertised for the active X11/XWayland desktop.

use eframe::egui::{Rect, pos2, vec2};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt, Window},
};

pub(super) fn work_areas() -> Vec<Rect> {
    let Ok((conn, screen)) = x11rb::connect(None) else {
        return Vec::new();
    };
    let root = conn.setup().roots[screen].root;
    let current = property(&conn, root, b"_NET_CURRENT_DESKTOP")
        .and_then(|values| values.first().copied())
        .unwrap_or_default();
    let per_monitor = format!("_GTK_WORKAREAS_D{current}");
    if let Some(values) = property(&conn, root, per_monitor.as_bytes()) {
        let areas: Vec<_> = values
            .as_chunks::<4>()
            .0
            .iter()
            .filter_map(rectangle)
            .collect();
        if !areas.is_empty() {
            return areas;
        }
    }
    // EWMH provides one rectangle per desktop on window managers without GNOME work areas.
    property(&conn, root, b"_NET_WORKAREA")
        .and_then(|values| rectangle(values.as_chunks::<4>().0.get(current as usize)?))
        .into_iter()
        .collect()
}

fn property(conn: &impl Connection, root: Window, name: &[u8]) -> Option<Vec<u32>> {
    let atom = conn.intern_atom(true, name).ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let reply = conn
        .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 2048)
        .ok()?
        .reply()
        .ok()?;
    Some(reply.value32()?.collect())
}

fn rectangle(values: &[u32; 4]) -> Option<Rect> {
    let [x, y, width, height] = *values;
    (width > 0 && height > 0 && width <= i32::MAX as u32 && height <= i32::MAX as u32).then(|| {
        Rect::from_min_size(
            pos2(x as i32 as f32, y as i32 as f32),
            vec2(width as f32, height as f32),
        )
    })
}

pub(super) fn work_area(bounds: Rect, advertised: &[Rect]) -> Rect {
    advertised
        .iter()
        .map(|area| bounds.intersect(*area))
        .filter(|area| area.is_positive())
        .max_by(|a, b| a.area().total_cmp(&b.area()))
        .unwrap_or(bounds)
}
