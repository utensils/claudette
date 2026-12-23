//! Status glyphs shared by the editor strip and Files panel.
use claudette::model::diff::{FileStatus, GitFileLayer, GitStatusEntry};
use egui::{Align2, Color32, Painter, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::file_tree::Badges;
use crate::theme::{
    ThemeTokens,
    fonts::{Type, Weight, mono},
};

#[derive(Clone, Copy)]
pub(super) struct Mark {
    pub label: &'static str,
    pub color: Color32,
}

fn color(t: &ThemeTokens, status: &FileStatus) -> Color32 {
    match status {
        FileStatus::Added => t.c.diff_added_text,
        FileStatus::Modified => t.c.accent_warning,
        FileStatus::Deleted => t.c.diff_removed_text,
        FileStatus::Renamed { .. } => t.c.diff_hunk_header,
    }
}

impl Mark {
    pub fn new(t: &ThemeTokens, entry: &GitStatusEntry) -> Self {
        let label = match entry.status {
            FileStatus::Added if entry.layer == GitFileLayer::Untracked => "U",
            FileStatus::Added => "A",
            FileStatus::Modified => "M",
            FileStatus::Deleted => "D",
            FileStatus::Renamed { .. } => "R",
        };
        Self {
            label,
            color: color(t, &entry.status),
        }
    }

    pub fn show(self, p: &Painter, at: egui::Pos2) {
        p.text(
            at,
            Align2::CENTER_CENTER,
            self.label,
            mono(Type::Micro.size(), Weight::SemiBold),
            self.color,
        );
    }
}

/// What the mark at the end of a row means.
pub fn tip(badges: &Badges, key: &str, dir: bool) -> Option<String> {
    use crate::i18n::{t, tf};
    if dir {
        let (count, _) = badges.folders.get(key)?;
        return Some(tf("modals", "files_changed_count", &[("count", count)]));
    }
    Some(match &badges.files.get(key)?.status {
        FileStatus::Added => t("modals", "files_status_added").into(),
        FileStatus::Modified => t("modals", "files_status_modified").into(),
        FileStatus::Deleted => t("modals", "files_status_deleted").into(),
        FileStatus::Renamed { from } => {
            tf("modals", "files_status_renamed_from", &[("from", from)])
        }
    })
}

/// Paint in from the right edge. Return where the filename should end.
pub fn row(p: &Painter, t: &ThemeTokens, badges: &Badges, key: &str, dir: bool, rect: Rect) -> f32 {
    let right = rect.right() - 8.0;
    let y = rect.center().y;
    if dir {
        if let Some((count, status)) = badges.folders.get(key) {
            let c = color(t, status);
            let label = p.layout_no_wrap(
                count.to_string(),
                mono(Type::Micro.size(), Weight::SemiBold),
                c,
            );
            let width = (label.size().x + 12.0).max(16.0);
            let rect = Rect::from_center_size(pos2(right - width / 2.0, y), vec2(width, 16.0));
            p.rect(
                rect,
                8.0,
                c.gamma_multiply(0.12),
                Stroke::new(1.0, c.gamma_multiply(0.30)),
                StrokeKind::Inside,
            );
            p.galley(rect.center() - label.size() / 2.0, label, c);
            return rect.left() - 4.0;
        }
    } else if let Some(status) = badges.files.get(key) {
        Mark::new(t, status).show(p, pos2(right - 7.0, y));
        return right - 18.0;
    }
    right
}
