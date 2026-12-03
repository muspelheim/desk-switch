//! Profile-local placement for the workspace and the movable tray panel.

use super::{file_progress, host::WORKSPACE_MIN_SIZE, popup};
use eframe::egui::{self, Pos2, Rect, Vec2, pos2, vec2};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winit::{
    dpi::{PhysicalPosition, PhysicalSize},
    event_loop::ActiveEventLoop,
    window::{Window, WindowAttributes},
};

#[cfg(target_os = "linux")]
mod x11;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
struct Location {
    position: [f32; 2],
    monitor: Option<String>,
    monitor_offset: [f32; 2],
}

#[derive(Debug, PartialEq, Deserialize, Serialize)]
struct Workspace {
    location: Location,
    client_size: [f32; 2],
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
struct Stored {
    workspace: Option<Workspace>,
    transfers: Option<Workspace>,
    quick_controls: Option<Location>,
}

pub(super) struct WindowLayout {
    path: PathBuf,
    stored: Stored,
    dirty: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Surface {
    Workspace,
    Transfers,
    QuickControls,
}

impl Surface {
    pub(super) fn from_viewport(id: egui::ViewportId) -> Option<Self> {
        if id == egui::ViewportId::ROOT {
            Some(Self::Workspace)
        } else if id == file_progress::id() {
            Some(Self::Transfers)
        } else if id == popup::id() {
            Some(Self::QuickControls)
        } else {
            None
        }
    }

    pub(super) fn resizable(self) -> bool {
        self != Self::QuickControls
    }

    fn minimum(self) -> Vec2 {
        match self {
            Self::Workspace => WORKSPACE_MIN_SIZE.into(),
            Self::Transfers => vec2(400.0, 240.0),
            Self::QuickControls => Vec2::splat(1.0),
        }
    }
}

struct Display {
    name: Option<String>,
    work: Rect,
    scale: f32,
}

struct Placement {
    position: Pos2,
    client: Vec2,
    minimum: Vec2,
}

impl Placement {
    pub(super) fn apply(self, attributes: WindowAttributes) -> WindowAttributes {
        attributes
            .with_position(physical_position(self.position))
            .with_inner_size(physical_size(self.client))
            .with_min_inner_size(physical_size(self.minimum))
    }
}

pub(super) fn set_tray_anchor(ctx: &egui::Context, x: i32, y: i32) {
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("tray-anchor"), pos2(x as f32, y as f32)));
}

impl WindowLayout {
    pub(super) fn load(profile: &Path) -> Self {
        let path = profile.join("windows.json");
        let stored = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            path,
            stored,
            dirty: false,
        }
    }

    pub(super) fn initial_attributes(
        &self,
        id: egui::ViewportId,
        ctx: &egui::Context,
        event_loop: &ActiveEventLoop,
        builder: &egui::ViewportBuilder,
    ) -> Option<WindowAttributes> {
        let surface = Surface::from_viewport(id)?;
        let displays = displays(event_loop);
        let primary = event_loop.primary_monitor().map(|monitor| {
            let position = monitor.position();
            let size = monitor.size();
            pos2(
                position.x as f32 + size.width as f32 / 2.0,
                position.y as f32 + size.height as f32 / 2.0,
            )
        });
        let anchor = ctx.data(|data| data.get_temp(egui::Id::new("tray-anchor")));
        let placement = self.placement(surface, &displays, primary, anchor, builder.inner_size)?;
        Some(placement.apply(egui_winit::create_winit_window_attributes(
            ctx,
            builder.clone(),
        )))
    }

    fn placement(
        &self,
        surface: Surface,
        displays: &[Display],
        primary: Option<Pos2>,
        tray_anchor: Option<Pos2>,
        fallback_size: Option<Vec2>,
    ) -> Option<Placement> {
        match surface {
            Surface::Workspace | Surface::Transfers => {
                let saved = if surface == Surface::Workspace {
                    self.stored.workspace.as_ref()
                } else {
                    self.stored.transfers.as_ref()
                };
                let display =
                    select_display(displays, saved.map(|value| &value.location), primary)?;
                let size = saved
                    .map(|value| Vec2::from(value.client_size))
                    .filter(|value| value.is_finite() && value.x > 0.0 && value.y > 0.0)
                    .or(fallback_size)
                    .unwrap_or_else(|| super::host::WORKSPACE_START_SIZE.into());
                let target = saved.map(|value| location_on(display, &value.location));
                Some(fit_window(display, target, size, surface.minimum()))
            }
            Surface::QuickControls => {
                // Menu entries without pointer coordinates use the current display's lower corner.
                let anchor = tray_anchor.filter(|point| *point != Pos2::ZERO);
                let saved = self.stored.quick_controls.as_ref();
                let display = select_display(displays, saved, anchor.or(primary))?;
                let margin = vec2(8.0, 8.0) * display.scale;
                let work = display.work.shrink2(margin.min(display.work.size() * 0.20));
                let client = (popup::preferred_size() * display.scale).min(work.size());
                let position = saved.map_or_else(
                    || {
                        let anchor = anchor.unwrap_or(work.right_bottom());
                        let clearance = 12.0 * display.scale;
                        let y = if anchor.y - work.top() > client.y + clearance {
                            anchor.y - client.y - clearance
                        } else {
                            anchor.y + clearance
                        };
                        pos2(anchor.x - 24.0 * display.scale, y)
                    },
                    |saved| location_on(display, saved),
                );
                Some(Placement {
                    position: clamp_position(work, position, client),
                    client,
                    minimum: vec2(1.0, 1.0),
                })
            }
        }
    }

    pub(super) fn keep_workspace_visible(&self, event_loop: &ActiveEventLoop, window: &Window) {
        if window.is_maximized() || window.is_minimized() == Some(true) {
            return;
        }
        let Ok(position) = window.outer_position() else {
            return;
        };
        let position = pos2(position.x as f32, position.y as f32);
        let current = window.outer_size();
        let outer =
            Rect::from_min_size(position, vec2(current.width as f32, current.height as f32));
        let displays = displays(event_loop);
        if displays
            .iter()
            .any(|monitor| monitor.work.contains_rect(outer))
        {
            return;
        }
        let Some(display) = select_display(&displays, None, Some(outer.center())) else {
            return;
        };
        let size = window.inner_size().to_logical::<f32>(window.scale_factor());
        let placement = fit_window(
            display,
            Some(position),
            vec2(size.width, size.height),
            Surface::Workspace.minimum(),
        );
        window.set_min_inner_size(Some(physical_size(placement.minimum)));
        window.set_outer_position(physical_position(placement.position));
        let _ = window.request_inner_size(physical_size(placement.client));
    }

    pub(super) fn remember(
        &mut self,
        surface: Surface,
        event_loop: &ActiveEventLoop,
        window: &Window,
    ) {
        if window.is_visible() != Some(true)
            || window.is_minimized() == Some(true)
            || window.is_maximized()
            || window.fullscreen().is_some()
        {
            return;
        }
        let Ok(position) = window.outer_position() else {
            return;
        };
        let point = pos2(position.x as f32, position.y as f32);
        let outer = window.outer_size();
        let title = Rect::from_min_size(
            point,
            vec2(outer.width as f32, 24.0 * window.scale_factor() as f32),
        );
        let displays = displays(event_loop);
        let Some(display) = displays
            .iter()
            .filter(|display| {
                let visible = display.work.intersect(title).size();
                visible.y > 12.0 && visible.x > 48.0
            })
            .max_by(|a, b| {
                a.work
                    .intersect(title)
                    .area()
                    .total_cmp(&b.work.intersect(title).area())
            })
        else {
            return;
        };
        let location = Location {
            position: point.into(),
            monitor: display.name.clone(),
            monitor_offset: ((point - display.work.min) / display.scale).into(),
        };
        match surface {
            Surface::Workspace | Surface::Transfers => {
                let size = window.inner_size().to_logical::<f32>(window.scale_factor());
                if size.width < 160.0 || size.height < 120.0 {
                    return;
                }
                let workspace = Workspace {
                    location,
                    client_size: [size.width, size.height],
                };
                let saved = if surface == Surface::Workspace {
                    &mut self.stored.workspace
                } else {
                    &mut self.stored.transfers
                };
                if saved.as_ref() != Some(&workspace) {
                    *saved = Some(workspace);
                    self.dirty = true;
                }
            }
            Surface::QuickControls => {
                if self.stored.quick_controls.as_ref() != Some(&location) {
                    self.stored.quick_controls = Some(location);
                    self.dirty = true;
                }
            }
        }
    }

    pub(super) fn save(&mut self) {
        if self.dirty {
            let result = serde_json::to_string_pretty(&self.stored)
                .map_err(anyhow::Error::from)
                .and_then(|data| crate::config::write_atomic(&self.path, &data));
            match result {
                Ok(()) => self.dirty = false,
                Err(error) => eprintln!("Could not save Desk Switch window positions: {error:#}"),
            }
        }
    }
}

fn select_display<'a>(
    displays: &'a [Display],
    saved: Option<&Location>,
    anchor: Option<Pos2>,
) -> Option<&'a Display> {
    if let Some(name) = saved.and_then(|location| location.monitor.as_deref())
        && let Some(display) = displays
            .iter()
            .find(|display| display.name.as_deref() == Some(name))
    {
        return Some(display);
    }
    if let Some(point) = saved
        .map(|location| location.position.into())
        .or(anchor)
        .filter(|point| point.is_finite())
    {
        displays.iter().min_by(|a, b| {
            let distance = |display: &Display| display.work.clamp(point).distance_sq(point);
            distance(a).total_cmp(&distance(b))
        })
    } else {
        displays.first()
    }
}

fn location_on(display: &Display, location: &Location) -> Pos2 {
    let offset = Vec2::from(location.monitor_offset);
    if display.name.is_some() && display.name == location.monitor && offset.is_finite() {
        display.work.min + offset * display.scale
    } else {
        location.position.into()
    }
}

fn clamp_position(work: Rect, position: Pos2, outer: Vec2) -> Pos2 {
    let limit = (work.max - outer).max(work.min);
    if position.is_finite() {
        position.clamp(work.min, limit)
    } else {
        (work.center() - outer / 2.0).clamp(work.min, limit)
    }
}

fn fit_window(display: &Display, position: Option<Pos2>, size: Vec2, minimum: Vec2) -> Placement {
    let frame = window_frame(display.scale);
    let available = (display.work.size() - frame).max(Vec2::splat(1.0));
    let minimum = (minimum * display.scale).min(available);
    let client = (size * display.scale).clamp(minimum, available);
    let outer = client + frame;
    let position = position.unwrap_or(display.work.center() - outer / 2.0);
    Placement {
        position: clamp_position(display.work, position, outer),
        client,
        minimum,
    }
}

fn physical_position(pos: Pos2) -> PhysicalPosition<i32> {
    PhysicalPosition::new(pos.x.round() as i32, pos.y.round() as i32)
}

fn physical_size(size: Vec2) -> PhysicalSize<u32> {
    PhysicalSize::new(size.x.round() as u32, size.y.round() as u32)
}

fn displays(event_loop: &ActiveEventLoop) -> Vec<Display> {
    #[cfg(target_os = "linux")]
    let work_areas = x11::work_areas();
    event_loop
        .available_monitors()
        .filter_map(|monitor| {
            let origin = monitor.position();
            let size = monitor.size();
            if size.width == 0 || size.height == 0 {
                return None;
            }
            let bounds = Rect::from_min_size(
                pos2(origin.x as f32, origin.y as f32),
                vec2(size.width as f32, size.height as f32),
            );
            #[cfg(windows)]
            let work = windows_work_area(bounds);
            #[cfg(target_os = "linux")]
            let work = x11::work_area(bounds, &work_areas);
            Some(Display {
                name: monitor.name(),
                work,
                scale: monitor.scale_factor() as f32,
            })
        })
        .collect()
}

#[cfg(windows)]
fn windows_work_area(bounds: Rect) -> Rect {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
    };
    let center = physical_position(bounds.center());
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: the point identifies the monitor and the initialized output lives for the call.
    let valid = unsafe {
        let monitor = MonitorFromPoint(
            POINT {
                x: center.x,
                y: center.y,
            },
            MONITOR_DEFAULTTONEAREST,
        );
        GetMonitorInfoW(monitor, &mut info) != 0
    };
    if valid {
        let rect = info.rcWork;
        let work = Rect::from_min_max(
            pos2(rect.left as f32, rect.top as f32),
            pos2(rect.right as f32, rect.bottom as f32),
        );
        if work.is_positive() {
            return work;
        }
    }
    bounds
}

#[cfg(windows)]
fn window_frame(scale: f32) -> Vec2 {
    use windows_sys::Win32::{
        Foundation::RECT,
        UI::{HiDpi::AdjustWindowRectExForDpi, WindowsAndMessaging::WS_OVERLAPPEDWINDOW},
    };
    let mut frame = RECT::default();
    // SAFETY: the call writes the decoration margins to a live local rectangle.
    let valid = unsafe {
        AdjustWindowRectExForDpi(
            &mut frame,
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            (96.0 * scale).round() as u32,
        )
    };
    if valid != 0 {
        vec2(
            (frame.right - frame.left) as f32,
            (frame.bottom - frame.top) as f32,
        )
    } else {
        vec2(24.0, 52.0) * scale
    }
}

#[cfg(target_os = "linux")]
fn window_frame(scale: f32) -> Vec2 {
    // X11 window managers add their frame on mapping. Allow room for the title and borders.
    vec2(24.0, 52.0) * scale
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(name: &str, origin: Pos2, extent: Vec2, scale: f32) -> Display {
        Display {
            name: Some(name.into()),
            work: Rect::from_min_size(origin, extent),
            scale,
        }
    }

    #[test]
    fn restores_an_attached_negative_monitor_and_clamps_after_disconnection() {
        let primary = screen("primary", pos2(0.0, 40.0), vec2(900.0, 620.0), 1.0);
        let external = screen("external", pos2(-1500.0, 30.0), vec2(1500.0, 900.0), 1.5);
        let saved = Location {
            position: [-1300.0, 220.0],
            monitor: Some("external".into()),
            monitor_offset: [80.0, 100.0],
        };
        let displays = [primary, external];
        let attached = select_display(&displays, Some(&saved), None).unwrap();
        assert_eq!(location_on(attached, &saved), pos2(-1380.0, 180.0));

        let remaining = select_display(&displays[..1], Some(&saved), None).unwrap();
        let placement = fit_window(
            remaining,
            Some(location_on(remaining, &saved)),
            vec2(1600.0, 950.0),
            Surface::Workspace.minimum(),
        );
        assert_eq!(placement.position, remaining.work.min);
        assert!(remaining.work.contains_rect(Rect::from_min_size(
            placement.position,
            placement.client + window_frame(1.0)
        )));
    }

    #[test]
    fn transfer_and_workspace_sizes_and_manually_placed_popup_are_independent() {
        let display = [screen("screen", pos2(0.0, 40.0), vec2(1200.0, 800.0), 1.0)];
        let location = |x, y| Location {
            position: [x, y],
            monitor: None,
            monitor_offset: [0.0; 2],
        };
        let layout = WindowLayout {
            path: PathBuf::new(),
            dirty: false,
            stored: Stored {
                workspace: Some(Workspace {
                    location: location(30.0, 65.0),
                    client_size: [850.0, 610.0],
                }),
                transfers: Some(Workspace {
                    location: location(325.0, 100.0),
                    client_size: [520.0, 320.0],
                }),
                quick_controls: Some(location(585.0, 61.0)),
            },
        };
        let placement = |surface| {
            layout
                .placement(surface, &display, None, Some(pos2(0.0, 820.0)), None)
                .unwrap()
        };
        assert_eq!(placement(Surface::Workspace).client, vec2(850.0, 610.0));
        assert_eq!(placement(Surface::Transfers).position, pos2(325.0, 100.0));
        assert_eq!(placement(Surface::Transfers).client, vec2(520.0, 320.0));
        assert_eq!(
            placement(Surface::QuickControls).position,
            pos2(585.0, 61.0)
        );
    }
}
