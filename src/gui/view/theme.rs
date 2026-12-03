//! Shared desktop appearance, theme settings and route colors.

use eframe::egui::{self, Color32, FontId, Stroke, Vec2};

pub(in crate::gui) struct Palette {
    pub(in crate::gui) bg: Color32,
    pub(in crate::gui) card: Color32,
    pub(in crate::gui) ink: Color32,
    pub(in crate::gui) muted: Color32,
    pub(in crate::gui) line: Color32,
    pub(in crate::gui) success: Color32,
    pub(in crate::gui) selection: Color32,
    pub(in crate::gui) accent: Color32,
    pub(in crate::gui) primary: Color32,
    pub(in crate::gui) error: Color32,
}

impl Palette {
    fn new(dark: bool) -> Self {
        if dark {
            Self {
                bg: Color32::from_rgb(16, 18, 26),
                card: Color32::from_rgb(25, 28, 41),
                ink: Color32::from_rgb(237, 241, 255),
                muted: Color32::from_rgb(169, 180, 203),
                line: Color32::from_rgb(55, 62, 85),
                success: Color32::from_rgb(129, 210, 170),
                selection: Color32::from_rgb(43, 49, 80),
                accent: Color32::from_rgb(161, 181, 255),
                primary: Color32::from_rgb(81, 91, 187),
                error: Color32::from_rgb(255, 155, 156),
            }
        } else {
            Self {
                bg: Color32::from_rgb(239, 242, 250),
                card: Color32::from_rgb(252, 253, 255),
                ink: Color32::from_rgb(30, 38, 63),
                muted: Color32::from_rgb(83, 95, 121),
                line: Color32::from_rgb(198, 208, 229),
                success: Color32::from_rgb(25, 107, 73),
                selection: Color32::from_rgb(226, 232, 252),
                accent: Color32::from_rgb(63, 81, 167),
                primary: Color32::from_rgb(62, 75, 170),
                error: Color32::from_rgb(161, 52, 65),
            }
        }
    }
}

pub(in crate::gui) fn palette(ui: &egui::Ui) -> Palette {
    Palette::new(ui.visuals().dark_mode)
}

pub(in crate::gui) fn motion(ctx: &egui::Context, reduced: bool) {
    let reduced = reduced || !super::super::splash::system_allows_motion();
    ctx.data_mut(|data| data.insert_temp(egui::Id::new("reduced-motion"), reduced));
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let mut style = (*ctx.style_of(theme)).clone();
        style.animation_time = if reduced { 0.0 } else { 0.16 };
        ctx.set_style_of(theme, style);
    }
}

pub(in crate::gui) fn style(ctx: &egui::Context, preference: &str) {
    let system_theme = match preference {
        "light" => egui::SystemTheme::Light,
        "system" => egui::SystemTheme::SystemDefault,
        _ => egui::SystemTheme::Dark,
    };
    ctx.send_viewport_cmd_to(
        egui::ViewportId::ROOT,
        egui::ViewportCommand::SetTheme(system_theme),
    );
    for id in [super::super::popup::id(), super::super::file_progress::id()] {
        if ctx.input(|input| input.raw.viewports.contains_key(&id)) {
            ctx.send_viewport_cmd_to(id, egui::ViewportCommand::SetTheme(system_theme));
        }
    }
    ctx.set_theme(match preference {
        "light" => egui::ThemePreference::Light,
        "system" => egui::ThemePreference::System,
        _ => egui::ThemePreference::Dark,
    });
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let colors = Palette::new(theme == egui::Theme::Dark);
        let mut style = (*ctx.style_of(theme)).clone();
        for (text, size) in [
            (egui::TextStyle::Body, 14.0),
            (egui::TextStyle::Button, 14.0),
            (egui::TextStyle::Heading, 26.0),
            (egui::TextStyle::Small, 12.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
        style.spacing.item_spacing = Vec2::new(10.0, 10.0);
        style.spacing.button_padding = Vec2::new(14.0, 9.0);
        style.spacing.interact_size.y = 34.0;
        style.spacing.slider_width = 240.0;
        let visuals = &mut style.visuals;
        visuals.override_text_color = None;
        visuals.weak_text_color = Some(colors.muted);
        visuals.hyperlink_color = colors.accent;
        visuals.error_fg_color = colors.error;
        visuals.panel_fill = colors.bg;
        visuals.extreme_bg_color = colors.bg;
        visuals.window_fill = colors.card;
        visuals.window_stroke = Stroke::new(1.0, colors.line);
        visuals.window_corner_radius = 12.into();
        visuals.menu_corner_radius = 8.into();
        visuals.selection.bg_fill = colors.primary;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.slider_trailing_fill = true;
        let widgets = &mut visuals.widgets;
        for widget in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            widget.fg_stroke.color = colors.ink;
            widget.corner_radius = 8.into();
        }
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, colors.line);
        widgets.inactive.bg_fill = colors.selection;
        widgets.inactive.weak_bg_fill = colors.card;
        widgets.inactive.bg_stroke = Stroke::new(1.0, colors.line);
        widgets.hovered.bg_fill = colors.selection;
        widgets.hovered.weak_bg_fill = colors.selection;
        widgets.hovered.bg_stroke = Stroke::new(1.0, colors.accent);
        widgets.active.bg_fill = colors.selection;
        widgets.active.weak_bg_fill = colors.selection;
        widgets.active.bg_stroke = Stroke::new(2.0, colors.accent);
        widgets.open.weak_bg_fill = colors.selection;
        widgets.open.bg_stroke = Stroke::new(1.0, colors.line);
        ctx.set_style_of(theme, style);
    }
}

pub(in crate::gui) fn peer_color(index: usize) -> Color32 {
    [
        Color32::from_rgb(126, 158, 255),
        Color32::from_rgb(197, 158, 252),
        Color32::from_rgb(105, 212, 238),
        Color32::from_rgb(245, 184, 130),
    ][index % 4]
}

pub(in crate::gui) fn contrast_color(color: Color32, dark: bool) -> Color32 {
    if dark {
        color
    } else {
        Color32::from_rgb(
            (f32::from(color.r()) * 0.55) as u8,
            (f32::from(color.g()) * 0.55) as u8,
            (f32::from(color.b()) * 0.55) as u8,
        )
    }
}
pub(in crate::gui) const THEMES: [(&str, &str); 3] = [
    ("dark", "Тёмная"),
    ("light", "Светлая"),
    ("system", "Как в системе"),
];
