//! Device glyphs and controls for attached and shared peripherals.

use super::{
    theme::{contrast_color, peer_color},
    workspace_model::DeviceSource,
};
use eframe::egui::{self, Color32, Stroke, Vec2};

#[derive(Clone, Copy, PartialEq)]
pub(in crate::gui) enum DeviceIcon {
    Keyboard,
    Mouse,
    Headphones,
    Microphone,
    Display,
}
impl DeviceIcon {
    pub(in crate::gui) const SHARED: [Self; 4] = [
        Self::Keyboard,
        Self::Mouse,
        Self::Headphones,
        Self::Microphone,
    ];
    pub(in crate::gui) fn index(self) -> usize {
        self as usize
    }
    fn label(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard",
            Self::Mouse => "Mouse",
            Self::Headphones => "Headphones / speakers",
            Self::Microphone => "Microphone",
            Self::Display => "Display",
        }
    }
    fn attached_names(self, inventory: &crate::workspace::devices::Inventory) -> Vec<&str> {
        let devices = match self {
            Self::Keyboard => &inventory.keyboards,
            Self::Mouse => &inventory.mice,
            Self::Headphones => &inventory.speakers,
            Self::Microphone => &inventory.microphones,
            Self::Display => {
                return inventory
                    .displays
                    .iter()
                    .map(|display| display.name.as_str())
                    .collect();
            }
        };
        devices
            .iter()
            .filter(|device| crate::gui::topology::phone_id(&device.id).is_none())
            .map(|device| device.name.as_str())
            .collect()
    }
}

pub(in crate::gui) fn paint_device(
    painter: &egui::Painter,
    icon: DeviceIcon,
    center: egui::Pos2,
    scale: f32,
    color: Color32,
) {
    let point = |x, y| center + Vec2::new(x, y) * scale;
    let stroke = |width: f32| Stroke::new((width * scale).max(0.8), color);
    let bar = |from: egui::Pos2, to: egui::Pos2| {
        let pixels = painter.ctx().pixels_per_point();
        let rect = egui::Rect::from_two_pos(from, to).expand(stroke(1.5).width * 0.5);
        let min = (rect.min.to_vec2() * pixels).round() / pixels;
        let max =
            ((rect.max.to_vec2() * pixels).round() / pixels).max(min + Vec2::splat(1.0 / pixels));
        painter.rect_filled(
            egui::Rect::from_min_max(min.to_pos2(), max.to_pos2()),
            0,
            color,
        );
    };
    match icon {
        DeviceIcon::Keyboard => {
            let rect = egui::Rect::from_center_size(center, Vec2::new(36.0, 22.0) * scale);
            painter.rect_stroke(rect, 4, stroke(1.5), egui::StrokeKind::Inside);
            for y in 0..2 {
                for x in 0..5 {
                    let p = rect.left_top()
                        + Vec2::new(6.0 + x as f32 * 5.8, 5.5 + y as f32 * 5.0) * scale;
                    painter.rect_filled(
                        egui::Rect::from_center_size(p, Vec2::new(2.6, 2.0) * scale),
                        0,
                        color,
                    );
                }
            }
            painter.line_segment([point(-8.0, 6.0), point(8.0, 6.0)], stroke(1.5));
        }
        DeviceIcon::Mouse => {
            let rect = egui::Rect::from_center_size(center, Vec2::new(17.0, 25.0) * scale);
            painter.rect_stroke(rect, 8, stroke(1.5), egui::StrokeKind::Inside);
            painter.line_segment([point(0.0, -10.0), point(0.0, -2.0)], stroke(1.5));
            painter.line_segment([point(-6.0, -2.0), point(6.0, -2.0)], stroke(1.0));
        }
        DeviceIcon::Headphones => {
            let points = (0..=18)
                .map(|i| {
                    let angle = std::f32::consts::PI * (i as f32 / 18.0);
                    point(-angle.cos() * 12.0, -angle.sin() * 12.0)
                })
                .collect::<Vec<_>>();
            painter.add(egui::Shape::line(points, stroke(2.0)));
            for offset in [-11.0, 11.0] {
                painter.rect_filled(
                    egui::Rect::from_center_size(point(offset, 4.0), Vec2::new(5.0, 12.0) * scale),
                    2,
                    color,
                );
            }
        }
        DeviceIcon::Microphone => {
            painter.rect_stroke(
                egui::Rect::from_center_size(point(0.0, -3.0), Vec2::new(9.0, 17.0) * scale),
                5,
                stroke(1.6),
                egui::StrokeKind::Inside,
            );
            painter.add(egui::Shape::line(
                [
                    (-9.0, 0.0),
                    (-9.0, 5.0),
                    (0.0, 10.0),
                    (9.0, 5.0),
                    (9.0, 0.0),
                ]
                .into_iter()
                .map(|(x, y)| point(x, y))
                .collect(),
                stroke(1.5),
            ));
            bar(point(0.0, 10.0), point(0.0, 15.0));
            bar(point(-5.0, 15.0), point(5.0, 15.0));
        }
        DeviceIcon::Display => {
            painter.rect_stroke(
                egui::Rect::from_center_size(point(0.0, -4.0), Vec2::new(32.0, 22.0) * scale),
                3,
                stroke(1.5),
                egui::StrokeKind::Inside,
            );
            bar(point(0.0, 7.0), point(0.0, 13.0));
            bar(point(-8.0, 13.0), point(8.0, 13.0));
        }
    }
}
pub(super) fn keyboard(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    paint_device(painter, DeviceIcon::Keyboard, center, 1.0, color);
}
pub(super) fn mouse(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    paint_device(painter, DeviceIcon::Mouse, center, 1.0, color);
}
pub(super) fn headphones(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    paint_device(painter, DeviceIcon::Headphones, center, 1.0, color);
}
pub(super) fn microphone(painter: &egui::Painter, center: egui::Pos2, color: Color32) {
    paint_device(painter, DeviceIcon::Microphone, center, 1.0, color);
}

pub(super) fn monitor(
    painter: &egui::Painter,
    center: egui::Pos2,
    width: f32,
    color: Color32,
    bg: Color32,
) {
    monitor_scaled(painter, center, width, 1.0, color, bg);
}
fn monitor_scaled(
    painter: &egui::Painter,
    center: egui::Pos2,
    width: f32,
    scale: f32,
    color: Color32,
    bg: Color32,
) {
    let screen = egui::Rect::from_center_size(center, Vec2::new(width, 98.0 * scale));
    painter.rect_filled(screen.expand(7.0 * scale), 12, color.gamma_multiply(0.06));
    painter.rect_filled(screen, 8, bg);
    painter.rect_stroke(
        screen,
        8,
        Stroke::new((2.0 * scale).max(1.0), color),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        egui::Rect::from_center_size(
            center + Vec2::new(0.0, 55.0) * scale,
            Vec2::new(4.0, 14.0) * scale,
        ),
        1,
        color,
    );
    painter.rect_filled(
        egui::Rect::from_center_size(
            center + Vec2::new(0.0, 64.0) * scale,
            Vec2::new(44.0, 3.0) * scale,
        ),
        2,
        color,
    );
}

pub(super) fn tower(painter: &egui::Painter, center: egui::Pos2, color: Color32, bg: Color32) {
    tower_scaled(painter, center, 1.0, color, bg);
}
fn tower_scaled(
    painter: &egui::Painter,
    center: egui::Pos2,
    scale: f32,
    color: Color32,
    bg: Color32,
) {
    let case = egui::Rect::from_center_size(center, Vec2::new(64.0, 94.0) * scale);
    painter.rect_filled(case.expand(7.0 * scale), 12, color.gamma_multiply(0.06));
    painter.rect_filled(case, 8, bg);
    painter.rect_stroke(
        case,
        8,
        Stroke::new((2.0 * scale).max(1.0), color),
        egui::StrokeKind::Inside,
    );
    painter.circle_stroke(
        center + Vec2::new(0.0, -23.0) * scale,
        5.0 * scale,
        Stroke::new((1.5 * scale).max(0.8), color),
    );
    for y in [2.0, 10.0, 18.0] {
        painter.line_segment(
            [
                center + Vec2::new(-16.0, y) * scale,
                center + Vec2::new(16.0, y) * scale,
            ],
            Stroke::new((1.5 * scale).max(0.8), color),
        );
    }
    painter.circle_filled(center + Vec2::new(0.0, 33.0) * scale, 2.0 * scale, color);
}

pub(super) fn attached_device_names(
    member: &crate::group::model::Member,
) -> Option<Vec<(DeviceIcon, Vec<&str>)>> {
    member.online.then(|| {
        DeviceIcon::SHARED
            .into_iter()
            .chain([DeviceIcon::Display])
            .map(|icon| (icon, icon.attached_names(&member.node.devices)))
            .filter(|(_, names)| !names.is_empty())
            .collect()
    })
}

pub(in crate::gui) fn attached_devices(ui: &mut egui::Ui, member: &crate::group::model::Member) {
    let tr = crate::i18n::tr;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let Some(devices) = attached_device_names(member) else {
            ui.weak(tr("Unavailable"));
            return;
        };
        if devices.is_empty() {
            ui.weak(tr("No devices detected"));
        }
        for (icon, names) in devices {
            let count = names.len();
            let count_text = (count > 1).then(|| {
                ui.painter().layout_no_wrap(
                    format!("×{count}"),
                    egui::TextStyle::Small.resolve(ui.style()),
                    ui.visuals().weak_text_color(),
                )
            });
            let width = 25.0 + count_text.as_ref().map_or(0.0, |text| text.size().x + 2.0);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, 22.0), egui::Sense::hover());
            let center = egui::pos2(rect.left() + 12.5, rect.center().y);
            paint_device(ui.painter(), icon, center, 0.60, ui.visuals().text_color());
            if let Some(text) = count_text {
                ui.painter().galley(
                    egui::pos2(rect.left() + 26.0, rect.center().y - text.size().y / 2.0),
                    text,
                    ui.visuals().weak_text_color(),
                );
            }
            let label = format!("{} · {}", tr("Attached"), tr(icon.label()));
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, &label));
            response.on_hover_ui(|ui| {
                ui.set_max_width(360.0);
                ui.strong(label);
                for name in names
                    .iter()
                    .copied()
                    .filter(|name| !name.is_empty())
                    .take(8)
                {
                    ui.label(name);
                }
                if count > 8 {
                    ui.weak("…");
                }
            });
        }
    });
}

fn device_icon(
    ui: &mut egui::Ui,
    icon: DeviceIcon,
    source: Option<&DeviceSource>,
    scale: f32,
) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(40.0, 34.0) * scale, egui::Sense::hover());
    let color = source
        .map(|source| {
            let color = contrast_color(peer_color(source.color_index), ui.visuals().dark_mode);
            if source.muted {
                color.gamma_multiply(0.55)
            } else {
                color
            }
        })
        .unwrap_or_else(|| ui.visuals().weak_text_color().gamma_multiply(0.5));
    paint_device(ui.painter(), icon, rect.center(), scale, color);
    if source.is_some_and(|source| source.muted) {
        ui.painter().line_segment(
            [
                rect.center() + Vec2::new(-15.0, 12.0) * scale,
                rect.center() + Vec2::new(15.0, -12.0) * scale,
            ],
            Stroke::new((1.5 * scale).max(1.0), color),
        );
    }
    response.on_hover_text(format!(
        "{} · {}{}",
        crate::i18n::tr(icon.label()),
        source
            .map(|source| source.name.clone())
            .unwrap_or_else(|| crate::i18n::tr("Not shared")),
        if source.is_some_and(|source| source.muted) {
            format!(" · {}", crate::i18n::tr("Mute"))
        } else {
            String::new()
        },
    ))
}

pub(in crate::gui) fn device_checkbox(
    ui: &mut egui::Ui,
    icon: DeviceIcon,
    value: &mut bool,
    label: &str,
    source: Option<&DeviceSource>,
    enabled: bool,
) -> egui::Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        device_icon(ui, icon, source, 0.65);
        ui.add_enabled(enabled, egui::Checkbox::new(value, crate::i18n::tr(label)))
    })
    .inner
}
