//! Version-to-version line diff in the reader: pick the
//! base version, Text (visible text, the default) or HTML, the `+N −M`
//! summary, then the hunks with collapsed unchanged lines between them.
//! The diff itself is `claudette::documents::diff` via `DocumentStore::diff`.

use egui::{Align2, Color32, Sense, vec2};

use claudette::model::{DiffKind, DiffOp, DiffRow, DocumentDiff};

use crate::documents_state::{DocsAction, Reader, Target};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::primitives::{label, text, text_font};
use crate::views::dashboard::segmented_sm;

const ROW_H: f32 = 20.0;
/// Where a line's text starts: two 4ch numbers, the 2ch sign and their gaps.
const TEXT_X: f32 = 107.0;

/// One drawn line: a row, or a gap of unchanged lines between hunks.
#[derive(Debug, Clone, PartialEq)]
pub enum Line<'a> {
    Gap(u32),
    Row(&'a DiffRow),
}

/// Rows and the unchanged-line gaps before, between and after the hunks.
pub fn lines(d: &DocumentDiff) -> Vec<Line<'_>> {
    let mut out = Vec::new();
    let mut next_old = 1u32;
    for hunk in &d.hunks {
        let first_old = hunk.iter().find_map(|r| r.old_line).unwrap_or(next_old);
        if first_old > next_old {
            out.push(Line::Gap(first_old - next_old));
        }
        for r in hunk {
            out.push(Line::Row(r));
            if let Some(n) = r.old_line {
                next_old = n + 1;
            }
        }
    }
    if d.old_lines >= next_old && !d.hunks.is_empty() {
        out.push(Line::Gap(d.old_lines - next_old + 1));
    }
    out
}

/// The Visible text | HTML | Side by side switch.
pub fn modes(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens, target: &Target, r: &Reader) {
    let mut kind = (!r.side_by_side).then_some(r.diff_kind);
    if segmented_sm(
        ui,
        t,
        &mut kind,
        &[
            (
                Some(DiffKind::Text),
                crate::i18n::t("documents", "review.mode_text"),
            ),
            (
                Some(DiffKind::Html),
                crate::i18n::t("documents", "review.mode_html"),
            ),
            (None, crate::i18n::t("documents", "review.mode_side")),
        ],
    )
    .changed()
    {
        let action = match kind {
            None => DocsAction::SideBySide(target.clone()),
            Some(kind) => DocsAction::SetDiffKind {
                target: target.clone(),
                kind,
            },
        };
        s.act(Action::Documents(action));
    }
}

/// `barred`: the review's bar over the reader already holds the mode switch
/// and the totals, and the history rail picks the versions.
pub fn show(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    target: &Target,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    barred: bool,
) {
    let shown = o.content.version.number;
    let base = r.diff_base();
    if !barred {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
            label(
                ui,
                text(
                    crate::i18n::t("documents", "chat.compare"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
            let from_label = base.map_or("—".to_string(), |b| format!("v{b}"));
            let resp = ui
                .button(from_label)
                .on_hover_text("Compare from another version");
            egui::Popup::menu(&resp).show(|ui| {
                for v in o.versions.iter().filter(|v| v.number != shown) {
                    if ui.button(format!("v{}", v.number)).clicked() {
                        s.act(Action::Documents(DocsAction::SetDiffFrom {
                            target: target.clone(),
                            from: v.number,
                        }));
                    }
                }
            });
            label(
                ui,
                text(format!("to v{shown}"), Type::Caption, t.c.text_muted),
            );
            ui.add_space(8.0);
            modes(ui, s, t, target, r);
            if !r.side_by_side
                && let Some(d) = r.diff.data.as_deref()
            {
                ui.add_space(8.0);
                label(
                    ui,
                    text_font(
                        format!("+{}", d.stats.added),
                        mono(Type::Meta.size(), Weight::Medium),
                        t.c.diff_added_text,
                    ),
                );
                label(
                    ui,
                    text_font(
                        format!("\u{2212}{}", d.stats.removed),
                        mono(Type::Meta.size(), Weight::Medium),
                        t.c.diff_removed_text,
                    ),
                );
            }
        });
        ui.add_space(12.0);
    }
    if r.side_by_side {
        if let Some(older) = r
            .older
            .data
            .as_deref()
            .filter(|a| Some(a.content.version.number) == base)
        {
            super::pane::pair(ui, s, t, r, older, o);
        } else {
            let note = if base.is_none() {
                "Choose another version to compare."
            } else {
                r.older
                    .error
                    .as_deref()
                    .unwrap_or(crate::i18n::t("documents", "review.diff_loading"))
            };
            ui.add(egui::Label::new(text(note, Type::Body, t.c.text_dim)).wrap());
        }
        return;
    }
    let Some(d) = r.diff.data.as_deref() else {
        match &r.diff.error {
            Some(e) => label(
                ui,
                text(
                    crate::i18n::tf("documents", "review.diff_failed", &[("message", &e)]),
                    Type::Body,
                    t.c.accent_error,
                ),
            ),
            None if base.is_none() => label(
                ui,
                text(
                    "There is no earlier version to compare with.",
                    Type::Body,
                    t.c.text_muted,
                ),
            ),
            None => crate::ui::primitives::loading_label(
                ui,
                t,
                crate::i18n::t("documents", "review.diff_loading"),
                std::time::Instant::now(),
            ),
        };
        return;
    };
    if d.too_large {
        label(
            ui,
            text(
                format!(
                    "{}. {}",
                    crate::i18n::t("documents", "review.too_large_title"),
                    crate::i18n::tf(
                        "documents",
                        "review.too_large_body",
                        &[("added", &d.stats.added), ("removed", &d.stats.removed)]
                    )
                ),
                Type::Body,
                t.c.text_muted,
            ),
        );
        return;
    }
    if d.hunks.is_empty() {
        let html = r.diff_kind == DiffKind::Html;
        let (note, offer) = super::wording::unchanged(html, r.html_changed, d.from, d.to);
        label(ui, text(note, Type::Body, t.c.text_muted));
        let view = crate::i18n::t("documents", "review.view_in_html");
        if offer
            && crate::ui::primitives::Button::new(view)
                .small()
                .show(ui, t)
                .clicked()
        {
            s.act(Action::Documents(DocsAction::SetDiffKind {
                target: target.clone(),
                kind: DiffKind::Html,
            }));
        }
        return;
    }
    // Lines wrap beside a fixed gutter. Keep both line numbers on the first
    // visual row, even for minified HTML.
    let font = mono(Type::Code.size(), Weight::Regular);
    let width = ui.available_width();
    let wrap = (width - TEXT_X - 8.).max(24.);
    for line in lines(d) {
        let row = match line {
            Line::Gap(n) => {
                let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_H), Sense::hover());
                if ui.is_rect_visible(rect) {
                    let p = ui.painter();
                    p.rect_filled(rect, 0., t.c.hover_bg_subtle);
                    p.text(
                        rect.left_center() + vec2(8., 0.),
                        Align2::LEFT_CENTER,
                        crate::i18n::tf("documents", "review.collapsed_gap", &[("count", &n)]),
                        mono(11., Weight::Regular),
                        t.c.text_dim,
                    );
                }
                continue;
            }
            Line::Row(row) => row,
        };
        let (bg, fg, mark) = match row.op {
            DiffOp::Ins => (t.c.diff_added_bg, t.c.diff_added_text, "+"),
            DiffOp::Del => (t.c.diff_removed_bg, t.c.diff_removed_text, "−"),
            DiffOp::Eq => (Color32::TRANSPARENT, t.c.text_dim, " "),
        };
        let shown_text = super::wording::clip_line(&row.text).into_owned();
        let mut job =
            egui::text::LayoutJob::simple(shown_text, font.clone(), t.c.text_primary, wrap);
        job.sections[0].format.line_height = Some(ROW_H);
        let g = ui.fonts_mut(|f| f.layout_job(job));
        let h = g.size().y.max(ROW_H);
        let (rect, _) = ui.allocate_exact_size(vec2(width, h), Sense::hover());
        if !ui.is_rect_visible(rect) {
            continue;
        }
        let p = ui.painter();
        p.rect_filled(rect, 0., bg);
        let top = rect.left_top() + vec2(0., ROW_H / 2.);
        for (n, x) in [(row.old_line, 38.), (row.new_line, 76.)] {
            if let Some(n) = n {
                p.text(
                    top + vec2(x, 0.),
                    Align2::RIGHT_CENTER,
                    n.to_string(),
                    font.clone(),
                    t.c.diff_line_number,
                );
            }
        }
        p.text(
            top + vec2(84., 0.),
            Align2::LEFT_CENTER,
            mark,
            font.clone(),
            fg,
        );
        let y = (h - g.size().y) * 0.5;
        p.galley(rect.min + vec2(TEXT_X, y), g, t.c.text_primary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::DiffStats;

    fn row(op: DiffOp, old: Option<u32>, new: Option<u32>) -> DiffRow {
        DiffRow {
            op,
            old_line: old,
            new_line: new,
            text: String::new(),
        }
    }

    #[test]
    fn gaps_surround_hunks() {
        let d = DocumentDiff {
            kind: DiffKind::Text,
            from: 1,
            to: 2,
            stats: DiffStats {
                added: 1,
                removed: 1,
            },
            summary: "+1 −1".into(),
            too_large: false,
            hunks: vec![
                vec![
                    row(DiffOp::Eq, Some(4), Some(4)),
                    row(DiffOp::Del, Some(5), None),
                    row(DiffOp::Ins, None, Some(5)),
                ],
                vec![row(DiffOp::Eq, Some(12), Some(12))],
            ],
            old_lines: 20,
            new_lines: 20,
        };
        let l = lines(&d);
        assert_eq!(l[0], Line::Gap(3));
        assert!(matches!(l[1], Line::Row(_)));
        assert_eq!(l[4], Line::Gap(6), "lines 6 to 11");
        assert_eq!(*l.last().unwrap(), Line::Gap(8), "lines 13 to 20");
    }
}
