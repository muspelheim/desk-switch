//! Layout for phone tiles in the topology graph.

use eframe::egui::{self, Rect};

#[derive(Clone, Copy)]
pub(in crate::gui) enum Density {
    Tray,
    Workspace { compression: f32 },
}

impl Density {
    pub(in crate::gui) fn workspace(visible_height: f32) -> Self {
        // The dashboard must reserve space for computer cards and sharing controls.
        const FULL_HEIGHT: f32 = 720.0;
        const COMPACT_HEIGHT: f32 = 530.0;
        let compression =
            ((FULL_HEIGHT - visible_height) / (FULL_HEIGHT - COMPACT_HEIGHT)).clamp(0.0, 1.0);
        Self::Workspace { compression }
    }

    pub(super) fn is_tray(self) -> bool {
        matches!(self, Self::Tray)
    }

    pub(super) fn size(self, tray: f32, workspace: f32, short_workspace: f32) -> f32 {
        match self {
            Self::Tray => tray,
            Self::Workspace { compression } => egui::lerp(workspace..=short_workspace, compression),
        }
    }
}

pub(super) struct PhoneLayout {
    count: usize,
    columns: usize,
    card_height: f32,
    row_height: f32,
    top_inset: f32,
    max_card_width: f32,
    pub(super) height: f32,
}
impl PhoneLayout {
    pub(super) fn new(width: f32, count: usize, density: Density) -> Self {
        let columns = (width / density.size(155.0, 235.0, 176.0))
            .floor()
            .clamp(1.0, 4.0) as usize;
        let columns = columns.min(count.max(1));
        let card_height = density.size(44.0, 58.0, 42.0);
        let row_height = card_height + 8.0;
        let height = if count == 0 {
            0.0
        } else {
            count.div_ceil(columns) as f32 * row_height + density.size(12.0, 16.0, 0.0)
        };
        Self {
            count,
            columns,
            card_height,
            row_height,
            top_inset: density.size(4.0, 7.0, 4.0),
            max_card_width: density.size(190.0, 280.0, 240.0),
            height,
        }
    }
    pub(super) fn bounds(&self, rect: Rect, peer_height: f32) -> Vec<Rect> {
        (0..self.count)
            .map(|index| {
                let row = index / self.columns;
                let column = index % self.columns;
                let row_count = self.columns.min(self.count - row * self.columns);
                let width = rect.width() / row_count as f32;
                Rect::from_center_size(
                    egui::pos2(
                        rect.left() + width * (column as f32 + 0.5),
                        rect.top()
                            + peer_height
                            + self.top_inset
                            + self.row_height * row as f32
                            + self.card_height * 0.5,
                    ),
                    egui::vec2((width - 8.0).min(self.max_card_width), self.card_height),
                )
            })
            .collect()
    }
}
