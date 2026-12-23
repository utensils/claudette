//! DiffViewer and PaneToolbar. Keep the file path and primary controls in
//! one row, and fold copy and edit into a menu at compact widths.
use super::{DiffPane, Lang, Mode};
use crate::backend::{Command, DiffSource, ToastKind};
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState, Pane, View};
use crate::theme::{
    ThemeTokens,
    fonts::{Type, Weight, mono},
};
use crate::ui::{
    markdown,
    pane_toolbar::{self, Segment},
};
use crate::views::{Cx, empty_state};
use claudette::model::diff::{FileDiff, FileStatus};
use egui::{Frame, Key, Margin, Rect, ScrollArea, Sense, Stroke, Ui, UiBuilder, pos2, vec2};
use std::sync::Arc;

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, ws: &str) {
    let Pane::Diff(pane) = s.pane(ws) else {
        return;
    };
    let t = cx.t;
    let path = &pane.path;
    let markdown = Lang::from_path(path) == Lang::Markdown;
    let back = if let DiffSource::Checkpoint { id, .. } = &pane.source {
        s.changes
            .get(ws)
            .and_then(|c| {
                c.checkpoints
                    .as_ref()?
                    .as_ref()
                    .ok()?
                    .iter()
                    .find(|cp| &cp.id == id)
            })
            .cloned()
    } else {
        None
    };
    let mut read = None;
    let mut rendered = pane.rendered;
    let mut editor = false;
    let mut back_clicked = false;
    let mut mode = s.diff_mode;
    let close = !egui::Popup::is_any_open(ui.ctx())
        && ui.memory(|m| m.focused().is_none() && m.top_modal_layer().is_none())
        && ui.input(|i| i.key_pressed(Key::Escape));
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 37.0), Sense::hover());
    ui.painter().hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let pad = if bar.width() >= 410.0 { 20.0 } else { 10.0 };
    let mut child = ui.new_child(
        UiBuilder::new()
            .max_rect(bar.shrink2(vec2(pad, 0.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    child.spacing_mut().item_spacing.x = pane_toolbar::GAP;
    let compact = bar.width() < if markdown { 288.0 } else { 240.0 };
    // A paired machine's worktree is read-only from here.
    let remote = crate::backend::remote::ids::is_remote(ws);
    let revision = match &pane.source {
        DiffSource::Commit { hash } => Some(hash.clone()),
        DiffSource::Worktree {
            layer: Some(crate::backend::Layer::Committed),
        } => Some("HEAD".into()),
        _ => None,
    };
    let copy_label = tr("chat", "diff_tooltip_copy_contents");
    let editor_label = tr("modals", "diff_open_in_editor");
    if compact && !remote {
        let more = pane_toolbar::button(&mut child, t, "more", "More diff actions");
        egui::Popup::menu(&more).show(|ui| {
            ui.set_min_width(164.0);
            if ui.button(copy_label).clicked() {
                read = Some(false);
                ui.close();
            }
            if ui.button(editor_label).clicked() {
                editor = true;
                ui.close();
            }
        });
    }
    let mut pair = |id: &str, active: bool, segments| {
        let (r, _) = child.allocate_exact_size(pane_toolbar::PAIR, Sense::hover());
        let id = child.scope_id().with(id);
        pane_toolbar::pair(&mut child, t, r, id, usize::from(active), segments)
    };
    let modes = [
        Segment::new("lines", tr("chat", "diff_tooltip_unified_view")),
        Segment::new("split-view", tr("chat", "diff_tooltip_split_view")),
    ];
    if let Some(i) = pair("mode", mode == Mode::Split, modes) {
        mode = [Mode::Unified, Mode::Split][i];
    }
    if markdown {
        let views = [
            Segment::new("compare", tr("chat", "diff_tooltip_diff_view")),
            Segment::new("show", tr("chat", "diff_tooltip_preview")),
        ];
        if let Some(i) = pair("view", rendered, views) {
            rendered = i == 1;
            if rendered && pane.preview.is_none() {
                read = Some(true);
            }
        }
    }
    if !compact && !remote {
        editor |= pane_toolbar::button(&mut child, t, "file-edit", editor_label).clicked();
        if pane_toolbar::button(&mut child, t, "copy", copy_label).clicked() {
            read = Some(false);
        }
    }
    if back.is_some() {
        back_clicked =
            pane_toolbar::button(&mut child, t, "arrow-left", "Back to checkpoint").clicked();
    }
    let name_rect = Rect::from_min_max(
        bar.min + vec2(pad, 0.0),
        pos2(child.min_rect().left() - 12.0, bar.bottom()),
    );
    if name_rect.width() > 8.0 {
        let font = mono(12.0, Weight::Regular);
        let char_w = ui.fonts_mut(|f| f.glyph_width(&font, ' '));
        let label = match &pane.source {
            DiffSource::Commit { hash } => format!("{path} @ {:.7}", hash),
            _ => path.clone(),
        };
        let name =
            super::super::file_viewer::elide_start(&label, (name_rect.width() / char_w) as usize);
        ui.painter()
            .with_clip_rect(name_rect.intersect(ui.clip_rect()))
            .text(
                name_rect.left_center(),
                egui::Align2::LEFT_CENTER,
                name,
                font,
                t.c.text_muted,
            );
        let tip = match &pane.source {
            DiffSource::Worktree { layer: Some(layer) } => format!("{path} ({})", layer.as_str()),
            DiffSource::Commit { hash } => format!("{path} @ {hash}"),
            DiffSource::Checkpoint { turn, .. } => format!("{path} (since turn {})", turn + 1),
            _ => path.clone(),
        };
        ui.interact(name_rect, ui.scope_id().with("diff-path"), Sense::hover())
            .on_hover_text(tip);
    }
    let request = pane.request;
    let path = path.clone();
    let line = pane
        .diff
        .as_ref()
        .and_then(|d| d.as_ref().ok())
        .and_then(|d| d.hunks.first())
        .map_or(1, |h| h.new_start.max(1) as usize);
    s.diff_mode = mode;
    if let Some(Pane::Diff(d)) = s.panes.get_mut(ws) {
        d.rendered = rendered;
    }
    if close {
        s.act(Action::ClosePane(ws.into()));
    }
    if editor {
        s.act(Action::OpenFileAt {
            workspace_id: ws.into(),
            path: path.clone(),
            jump: crate::editor::Jump::Caret(line),
        });
    }
    if let Some(cp) = back.filter(|_| back_clicked) {
        s.act(Action::OpenCheckpoint {
            workspace_id: ws.into(),
            checkpoint: cp,
        });
    }
    if let Some(preview) = read
        && let Some(worktree) = s.workspace(ws).and_then(|w| w.worktree_path.clone())
    {
        s.send(Command::ReadDiffText {
            revision,
            workspace_id: ws.into(),
            path,
            worktree,
            request,
            preview,
        });
    }
}

fn deleted_source(diff: &FileDiff) -> Option<String> {
    if diff.is_binary {
        return None;
    }
    let lines: Vec<_> = diff
        .hunks
        .iter()
        .flat_map(|h| &h.lines)
        .filter(|l| l.old_line_number.is_some())
        .map(|l| l.content.as_str())
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n") + "\n")
}

pub fn receive_text(
    s: &mut AppState,
    ws: &str,
    request: u64,
    preview: bool,
    result: Result<String, String>,
) {
    let Some(Pane::Diff(d)) = s.panes.get_mut(ws) else {
        return;
    };
    if d.request != request {
        return;
    }
    if preview {
        d.preview = Some(result.map(|text| Arc::new(markdown::parse_blocks(&text))));
        return;
    }
    if s.view != View::Workspace || s.selected_workspace.as_deref() != Some(ws) {
        return;
    }
    let text = result.ok().or_else(|| {
        if d.file.status != FileStatus::Deleted {
            return None;
        }
        deleted_source(d.diff.as_ref()?.as_ref().ok()?)
    });
    if let Some(text) = text {
        s.act(Action::Copy(text));
    } else {
        s.toasts
            .push(ToastKind::Error, tr("chat", "diff_tooltip_copy_failed"));
    }
}

/// `.truncatedBanner`.
fn banner(ui: &mut Ui, t: &ThemeTokens, size: u64) {
    let size = crate::backend::viewer::format_bytes(size);
    Frame::NONE
        .fill(t.c.accent_primary.gamma_multiply(0.08))
        .stroke(Stroke::new(1., t.c.accent_primary.gamma_multiply(0.2)))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let text = tf("chat", "diff_preview_truncated", &[("size", &size)]);
            let text = crate::ui::primitives::text(text, Type::Caption, t.c.text_muted);
            ui.add(egui::Label::new(text).wrap());
        });
    ui.add_space(16.);
}

/// The Markdown preview shows only the start of a file this long.
pub fn cut_preview(s: &mut AppState, ws: &str, request: u64, size: Option<u64>) {
    if let Some(Pane::Diff(d)) = s.panes.get_mut(ws)
        && d.request == request
    {
        d.cut = size;
    }
}

pub(super) fn preview(ui: &mut Ui, t: &ThemeTokens, pane: &DiffPane) {
    match &pane.preview {
        None => {
            empty_state(ui, t, tr("chat", "diff_preview_loading"));
        }
        Some(Err(e)) => empty_state(ui, t, &tf("chat", "diff_preview_failed", &[("error", e)])),
        Some(Ok(blocks)) => {
            ScrollArea::vertical()
                .id_salt(("preview", pane.request))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // `.previewBody`
                    let side = (ui.available_width() - 880.0).max(0.0) / 2.0 + 32.0;
                    let margin = Margin {
                        left: side as _,
                        right: side as _,
                        top: 24,
                        bottom: 40,
                    };
                    Frame::NONE.inner_margin(margin).show(ui, |ui| {
                        if let Some(size) = pane.cut {
                            banner(ui, t, size);
                        }
                        markdown::render_blocks(
                            ui,
                            t,
                            blocks,
                            &markdown::Style::preview(t, markdown::Surface::Diff),
                            ("diff-preview", pane.request),
                        );
                    });
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::diff::DiffFile;
    fn fixture() -> AppState {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        let mut pane = DiffPane::new(
            7,
            DiffFile {
                path: "notes.md".into(),
                status: FileStatus::Deleted,
                additions: None,
                deletions: None,
            },
            DiffSource::Worktree { layer: None },
        );
        pane.set_diff(Ok(claudette::diff::parse_unified_diff(
            "--- a/notes.md\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-previous\n-content\n",
            "notes.md",
        )
        .into()));
        s.panes.insert("w".into(), Pane::Diff(Box::new(pane)));
        s
    }

    #[test]
    fn copy_drops_late_reads_and_reconstructs_a_deleted_file() {
        let mut s = fixture();
        receive_text(&mut s, "w", 6, false, Ok("stale".into()));
        s.view = View::Dashboard;
        receive_text(&mut s, "w", 7, false, Ok("stale".into()));
        assert!(s.actions.is_empty());
        s.view = View::Workspace;
        receive_text(&mut s, "w", 7, false, Err("missing".into()));
        assert!(matches!(s.actions.as_slice(),[Action::Copy(text)] if text=="previous\ncontent\n"));
    }

    #[test]
    fn a_cut_preview_says_how_long_the_file_is() {
        let mut s = fixture();
        receive_text(&mut s, "w", 7, true, Ok("# Preview".into()));
        cut_preview(&mut s, "w", 6, Some(9));
        cut_preview(&mut s, "w", 7, Some(3 * 1024 * 1024));
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let Some(Pane::Diff(d)) = s.panes.get_mut("w") else {
            panic!()
        };
        let size = crate::backend::viewer::format_bytes(3 * 1024 * 1024);
        let text = tf("chat", "diff_preview_truncated", &[("size", &size)]);
        let mut stage = crate::ui::testing::Stage::new(600., 400.);
        stage.frame(vec![], Default::default(), |ui| preview(ui, &t, d));
        assert!(stage.at(&text).top() < stage.at("Preview").top());
        d.cut = None;
        stage.frame(vec![], Default::default(), |ui| preview(ui, &t, d));
        assert!(!stage.has(&text));
    }

    #[test]
    fn preview_parses_once_and_is_invalidated_together_with_diff() {
        let mut s = fixture();
        receive_text(&mut s, "w", 7, true, Ok("# Preview".into()));
        let Some(Pane::Diff(d)) = s.panes.get_mut("w") else {
            panic!()
        };
        assert!(matches!(
            d.preview.as_ref().unwrap().as_ref().unwrap().as_slice(),
            [markdown::Block::Heading { .. }]
        ));
        d.reset();
        assert!(d.preview.is_none());
        assert!(s.actions.is_empty());
    }
}
