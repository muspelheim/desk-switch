//! A workspace arrangement describes input edges; it never changes OS display
//! settings or issues DDC commands. OS-relative groups move as rigid components.

#[path = "layout/arrangement.rs"]
mod arrangement;
#[path = "layout/binding.rs"]
mod binding;
#[path = "layout/geometry.rs"]
mod geometry;
#[path = "layout/routing.rs"]
mod routing;
#[path = "layout/scene.rs"]
mod scene;
#[path = "layout/stamp.rs"]
mod stamp;
#[cfg(test)]
#[path = "layout/tests.rs"]
mod tests;

use super::model::Key;
use crate::edge::{Entry, NativeScreen, ScreenRect, Side};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub use arrangement::{draft, move_component, validate};
pub use binding::{configured_shared, native_target, shared_binding};
#[cfg(test)]
pub use routing::routes_for;
pub use routing::{RoutingCache, resolve_crossing};
pub use scene::scene;

pub const SHARED: &str = "shared";
const LIMIT: i32 = 1_000_000;

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Size {
    pub width: u32,
    pub height: u32,
}
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default)]
pub struct Layout {
    pub revision: u64,
    pub positions: BTreeMap<String, Point>,
    pub shared_size: Option<Size>,
}
impl Layout {
    pub fn validate_shape(&self) -> Result<()> {
        ensure!(
            self.revision < u64::MAX && self.positions.len() <= 4096,
            "Invalid display arrangement size or revision"
        );
        ensure!(
            self.positions.iter().all(|(key, point)| (key == SHARED
                || super::model::valid_key(key).is_ok())
                && point.x.abs_diff(0) <= LIMIT as u32
                && point.y.abs_diff(0) <= LIMIT as u32),
            "Invalid display arrangement component or position"
        );
        if let Some(size) = self.shared_size {
            ensure!(
                size.width >= 2 && size.height >= 2 && size.width <= 65536 && size.height <= 65536,
                "Invalid shared display size"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum DisplayTarget {
    Ordinary { computer: Key, display: String },
    Shared { computer: Key },
}
impl DisplayTarget {
    pub fn computer(&self) -> &str {
        match self {
            Self::Ordinary { computer, .. } | Self::Shared { computer } => computer,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Activation {
    pub target: DisplayTarget,
    pub entry: Entry,
}
#[derive(Clone, Debug)]
pub struct Surface {
    pub id: String,
    pub label: String,
    pub computer: Option<Key>,
    pub component: String,
    pub rect: Option<ScreenRect>,
    pub target: Option<DisplayTarget>,
    pub shared: bool,
    pub online: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub native: Option<NativeScreen>,
}
#[derive(Clone, Debug)]
pub struct Component {
    pub id: String,
    pub label: String,
    pub surfaces: Vec<String>,
    pub bounds: Option<ScreenRect>,
    pub origin: Point,
}
#[derive(Clone, Debug)]
pub struct Contact {
    pub from: String,
    pub to: String,
    pub side: Side,
    pub start: u16,
    pub end: u16,
    pub id: u64,
}
#[derive(Clone, Debug, Default)]
pub struct Scene {
    pub surfaces: Vec<Surface>,
    pub components: Vec<Component>,
    pub contacts: Vec<Contact>,
    pub problems: Vec<String>,
    pub revision: u64,
}
