//! Right sidebar: the PR banner
//! (`pr_banner`) when the workspace has one, a tab bar whose bottom border
//! continues the center header's (54px alone, 39px under the banner), then
//! Files, Changes, and Agents.

mod groups;
mod summary;

use claudette::model::diff::{DiffFile, FileStatus};
use egui::{Rect, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

use crate::backend::{DiffSource, GitOp, Layer};
use crate::i18n::t as tr;
use crate::state::{Action, AppState, Pane, RightTab};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, radius, truncated};
use crate::ui::scroll_now;

use super::{Cx, empty_state};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let Some(ws_id) = s.selected_workspace.clone() else {
        return;
    };
    crate::workspace_refresh::poll(ui.ctx(), s, &ws_id);
    // Badges only for non-zero counts.
    let changes_n = s
        .changes
        .get(&ws_id)
        .and_then(|c| c.files.as_ref())
        .and_then(|f| f.as_ref().ok())
        .map(Vec::len)
        .filter(|n| *n > 0);
    let agents_n = Some(crate::tasks::badge(s, &ws_id)).filter(|n| *n > 0);
    let banner = super::pr_banner::show(ui, s, t, &ws_id);
    tab_bar(ui, s, t, changes_n, agents_n, banner);
    if s.right_tab == RightTab::Files {
        super::explorer::show(ui, s, t, &ws_id);
        return;
    }
    let list_rect = ui.available_rect_before_wrap();
    ui.allocate_ui(list_rect.size(), |ui| {
        let key = egui::Id::unique(("right-list-wheel", s.right_tab as u8));
        let area = ScrollArea::vertical()
            .id_salt(("right-list", s.right_tab as u8))
            .auto_shrink([false, false]);
        let (area, ahead) = scroll_now::begin(ui, key, area);
        let out = area.show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    match s.right_tab {
                        RightTab::Files => {}
                        RightTab::Changes => changes(ui, s, t, &ws_id),
                        RightTab::Agents => super::agents_panel::show(ui, s, t, &ws_id),
                    }
                });
            scroll_now::drawn(ui, ahead);
        });
        scroll_now::end(ui, key, &out);
        if s.right_tab == RightTab::Agents {
            super::agents_panel::tasks::pill(ui, s, t, list_rect);
        }
    });
}

fn tab_bar(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    changes: Option<usize>,
    agents: Option<usize>,
    banner: bool,
) {
    // Under the PR banner the strip drops to `--tab-bar-h`.
    let (_, h) =
        super::pr_banner::header_geometry(t.layout.workspace_header_h, t.layout.tab_bar_h, banner);
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter().clone();
    p.rect_filled(bar, 0.0, t.sidebar_tab_bar_bg);
    p.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, t.c.sidebar_border),
    );
    let tabs = [
        (RightTab::Files, tr("common", "rs_tab_files"), None),
        (RightTab::Changes, tr("common", "rs_tab_changes"), changes),
        (RightTab::Agents, tr("chat", "rail_tab_agents"), agents),
    ];
    let w = bar.width() / tabs.len() as f32;
    for (i, (tab, label, badge)) in tabs.into_iter().enumerate() {
        let r = Rect::from_min_size(pos2(bar.left() + w * i as f32, bar.top()), vec2(w, h - 1.0));
        let resp = ui.interact(r, ui.scope_id().with(("rtab", i)), Sense::click());
        let active = s.right_tab == tab;
        let fg = if active || resp.hovered() {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let lg = p.layout_no_wrap(
            label.to_string(),
            sans(Type::Body.size(), Weight::Medium),
            fg,
        );
        let bc = if active { t.c.text_muted } else { t.c.text_dim };
        let bg = badge.map(|n| {
            p.layout_no_wrap(n.to_string(), mono(Type::Micro.size(), Weight::Regular), bc)
        });
        let total = lg.size().x + bg.as_ref().map(|b| b.size().x + 6.0).unwrap_or(0.0);
        let x0 = r.center().x - total / 2.0;
        let lw = lg.size().x;
        // Centred in the tab less its 2px bottom border.
        let cy = r.center().y - 1.0;
        p.galley(pos2(x0, cy - lg.size().y / 2.0), lg, fg);
        if let Some(b) = bg {
            p.galley(pos2(x0 + lw + 6.0, cy - b.size().y / 2.0), b, bc);
        }
        if active {
            // 2px bottom border in --text-primary, over the bar's own.
            p.rect_filled(
                Rect::from_min_max(
                    pos2(r.left(), bar.bottom() - 3.0),
                    pos2(r.right(), bar.bottom() - 1.0),
                ),
                0.0,
                t.c.text_primary,
            );
        }
        if resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            s.right_tab = tab;
        }
    }
}

pub fn status_mark(t: &ThemeTokens, s: &FileStatus) -> (&'static str, egui::Color32) {
    match s {
        FileStatus::Added => ("A", t.c.diff_added_text),
        FileStatus::Modified => ("M", t.c.accent_warning),
        FileStatus::Deleted => ("D", t.c.diff_removed_text),
        FileStatus::Renamed { .. } => ("R", t.c.diff_hunk_header),
    }
}

/// A hover action on a Changes row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowAction {
    OpenFile,
    Stage,
    Unstage,
    Discard,
    Delete,
}

impl RowAction {
    fn glyph(self) -> (&'static str, &'static str) {
        match self {
            RowAction::OpenFile => ("file-edit", tr("common", "rs_open_in_editor")),
            RowAction::Stage => ("add", tr("common", "rs_stage")),
            RowAction::Unstage => ("remove", tr("common", "rs_unstage")),
            RowAction::Discard => ("undo", tr("common", "rs_discard_changes")),
            RowAction::Delete => ("delete", tr("common", "rs_delete")),
        }
    }
}

fn layer_actions(layer: Option<Layer>, deleted: bool) -> Vec<RowAction> {
    let mut v = Vec::new();
    if !deleted {
        v.push(RowAction::OpenFile);
    }
    match layer {
        Some(Layer::Unstaged) => {
            v.push(RowAction::Stage);
            v.push(RowAction::Discard);
        }
        Some(Layer::Untracked) => {
            v.push(RowAction::Stage);
            v.push(RowAction::Delete);
        }
        Some(Layer::Staged) => v.push(RowAction::Unstage),
        _ => {}
    }
    v
}

fn changes(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws_id: &str) {
    summary::show(ui, s, t, ws_id);
    let mut actions = Vec::new();
    let c = s.changes.get(ws_id);
    let busy = c.is_some_and(|c| c.git_busy);
    let staged = c.and_then(|c| c.staged.as_ref());
    let files = c.and_then(|c| c.files.as_ref());
    let commits = c
        .and_then(|c| c.history.as_ref())
        .map(|h| h.commits.as_slice())
        .unwrap_or_default();
    let grouped = staged.is_some_and(|g| {
        !(g.staged.is_empty()
            && g.unstaged.is_empty()
            && g.untracked.is_empty()
            && g.committed.is_empty())
    });
    let selected = match s.panes.get(ws_id) {
        Some(Pane::Diff(d)) => Some((d.path.clone(), d.source.clone())),
        _ => None,
    };
    match files {
        None => empty_state(ui, t, tr("common", "rs_loading")),
        Some(Err(e)) => empty_state(ui, t, e),
        Some(Ok(list)) if list.is_empty() => empty_state(ui, t, tr("common", "rs_no_changes")),
        Some(Ok(list)) => match staged {
            Some(g) if grouped => {
                let clean = g.staged.is_empty() && g.unstaged.is_empty() && g.untracked.is_empty();
                if !clean {
                    section_title(ui, t, tr("chat", "rail_changes_uncommitted"), 4.);
                }
                for (label, layer, files, accent) in [
                    (
                        tr("common", "rs_group_staged"),
                        Layer::Staged,
                        &g.staged,
                        t.c.text_muted,
                    ),
                    (
                        tr("common", "rs_group_unstaged"),
                        Layer::Unstaged,
                        &g.unstaged,
                        t.c.accent_warning,
                    ),
                    (
                        tr("common", "rs_group_untracked"),
                        Layer::Untracked,
                        &g.untracked,
                        t.c.text_dim,
                    ),
                ] {
                    file_group(
                        ui,
                        &mut actions,
                        t,
                        ws_id,
                        label,
                        Some(layer),
                        files,
                        accent,
                        busy,
                        &selected,
                    );
                }
                if !g.committed.is_empty() || !commits.is_empty() {
                    let above = if clean { 4. } else { 2. };
                    section_title(ui, t, tr("chat", "rail_changes_committed"), above);
                    file_group(
                        ui,
                        &mut actions,
                        t,
                        ws_id,
                        tr("common", "rs_group_committed"),
                        Some(Layer::Committed),
                        &g.committed,
                        t.c.diff_added_text,
                        busy,
                        &selected,
                    );
                    groups::history(ui, t, ws_id, commits, &selected, &mut actions);
                }
            }
            // Flat fallback (no grouped data).
            _ => {
                for f in list {
                    row_with_actions(ui, &mut actions, t, ws_id, f, None, busy, &selected);
                }
            }
        },
    }
    for action in actions {
        s.act(action);
    }
    checkpoints(ui, s, t, ws_id);
}

/// 8px above, less the margin `above` it collapses with.
fn section_title(ui: &mut Ui, t: &ThemeTokens, title: &str, above: f32) {
    ui.add_space(8. - above);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 16.), Sense::hover());
    let font = sans(Type::Caption.size(), Weight::Medium);
    let g = truncated(ui, title, font, t.c.text_muted, r.width() - 16.);
    let at = pos2(r.left() + 8., r.center().y - g.size().y / 2.);
    ui.painter().galley(at, g, t.c.text_muted);
    ui.add_space(2.);
}

#[allow(clippy::too_many_arguments)]
fn file_group(
    ui: &mut Ui,
    pending: &mut Vec<Action>,
    t: &ThemeTokens,
    ws_id: &str,
    label: &str,
    layer: Option<Layer>,
    files: &[DiffFile],
    accent: egui::Color32,
    busy: bool,
    selected: &Option<(String, DiffSource)>,
) {
    if files.is_empty() {
        return;
    }
    let start = ui.cursor().min;
    let group = groups::Group {
        ws: ws_id,
        label,
        layer,
        count: files.len(),
        busy,
    };
    let (open, picked) = group.header(ui, t);
    if let Some(op) = picked {
        pending.push(Action::GitGroup {
            workspace_id: ws_id.into(),
            paths: files.iter().map(|file| file.path.clone()).collect(),
            op,
            confirmed: false,
        });
    }
    if open {
        for f in files {
            row_with_actions(ui, pending, t, ws_id, f, layer, busy, selected);
        }
    }
    groups::border(ui, start, accent);
}

#[allow(clippy::too_many_arguments)]
fn row_with_actions(
    ui: &mut Ui,
    pending: &mut Vec<Action>,
    t: &ThemeTokens,
    ws_id: &str,
    f: &DiffFile,
    layer: Option<Layer>,
    busy: bool,
    selected: &Option<(String, DiffSource)>,
) {
    let is_sel = selected
        .as_ref()
        .is_some_and(|(p, src)| *p == f.path && *src == DiffSource::Worktree { layer });
    // A paired machine's worktree is read-only from here.
    let actions = if crate::backend::remote::ids::is_remote(ws_id) {
        Vec::new()
    } else {
        layer_actions(layer, f.status == FileStatus::Deleted)
    };
    let (resp, mut picked) = change_row(ui, t, f, &actions, is_sel, busy);
    if !busy
        && let Some(which) = actions
            .iter()
            .find(|a| matches!(a, RowAction::Discard | RowAction::Delete))
    {
        crate::ui::menu::context(&resp, t, |ui| {
            let (icon, label) = if *which == RowAction::Delete {
                ("delete", tr("common", "rs_delete_file_menu"))
            } else {
                ("undo", tr("common", "rs_discard_changes_menu"))
            };
            let item = crate::ui::menu::Item {
                label,
                icon,
                ..Default::default()
            };
            if crate::ui::menu::item(ui, t, item) {
                picked = Some(*which);
                ui.close();
            }
        });
    }
    let ws = ws_id.to_string();
    match picked {
        Some(RowAction::OpenFile) => pending.push(Action::OpenFile {
            workspace_id: ws,
            path: f.path.clone(),
        }),
        Some(a) => {
            let op = match a {
                RowAction::Stage => GitOp::Stage,
                RowAction::Unstage => GitOp::Unstage,
                RowAction::Discard => GitOp::Discard { untracked: false },
                _ => GitOp::Discard { untracked: true },
            };
            pending.push(Action::GitFileOp {
                workspace_id: ws,
                path: f.path.clone(),
                op,
                confirmed: !matches!(op, GitOp::Discard { .. }),
            });
        }
        None if resp.clicked() => pending.push(Action::OpenDiff {
            workspace_id: ws,
            file: f.clone(),
            layer,
        }),
        // Not on one of the row's own buttons.
        None if resp.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_pressed()) => {
            pending.push(Action::PressDiff {
                workspace_id: ws,
                file: f.clone(),
                layer,
            })
        }
        None => {}
    }
}

fn change_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    f: &DiffFile,
    actions: &[RowAction],
    selected: bool,
    busy: bool,
) -> (egui::Response, Option<RowAction>) {
    let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.1), Sense::hover());
    // Beside the group's 2px edge.
    let rect = Rect::from_min_max(pos2(full.left() + 2., full.top()), full.max);
    let resp = ui.interact(rect, ui.next_auto_id(), Sense::click());
    ui.skip_ahead_auto_ids(1);
    let hovered = ui.rect_contains_pointer(rect);
    let p = ui.painter().clone();
    if selected || hovered {
        let fill = if hovered {
            t.c.hover_bg
        } else {
            t.c.selected_bg
        };
        p.rect_filled(rect, radius(6.), fill);
    }
    let cy = rect.center().y;
    let (mark, mc) = status_mark(t, &f.status);
    p.text(
        pos2(rect.left() + 8. + 7.15, cy),
        egui::Align2::CENTER_CENTER,
        mark,
        mono(13., Weight::Bold),
        mc,
    );
    // The actions keep their room, so the counts don't move on hover.
    let mut right = rect.right() - 8.;
    let mut picked = None;
    for a in actions.iter().rev() {
        let r = Rect::from_min_size(pos2(right - 18., cy - 9.), Vec2::splat(18.));
        right = r.left() - 1.;
        let id = resp.id.with(("change-act", &f.path, *a as u8));
        let enabled = !busy || *a == RowAction::OpenFile;
        let b = ui.interact(
            r,
            id,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if !(hovered || selected || b.has_focus()) {
            continue;
        }
        let (glyph, tip) = a.glyph();
        let fg = if !enabled {
            t.c.text_faint
        } else if b.hovered() || b.has_focus() {
            p.rect_filled(r, radius(4.), t.c.hover_bg);
            match a {
                RowAction::Discard | RowAction::Delete => t.c.diff_removed_text,
                _ => t.c.text_primary,
            }
        } else {
            t.c.text_dim
        };
        icons::paint(&p, r.shrink(2.), glyph, fg);
        if b.on_hover_text(tip).clicked() {
            picked = Some(*a);
        }
    }
    right -= if actions.is_empty() { 8. } else { 7. };
    let small = mono(Type::Micro.size(), Weight::Regular);
    for (n, sign, color) in [
        (f.deletions, "−", t.c.diff_removed_text),
        (f.additions, "+", t.c.diff_added_text),
    ] {
        let Some(n) = n else { continue };
        let g = p.layout_no_wrap(format!("{sign}{n}"), small.clone(), color);
        let at = pos2(right - g.size().x, cy - g.size().y / 2.);
        right = at.x - 6.;
        p.galley(at, g, color);
    }
    if f.additions.is_some() || f.deletions.is_some() {
        right -= 2.;
    }
    let (dir, name) = f.path.rsplit_once('/').unwrap_or(("", &f.path));
    let left = rect.left() + 8. + 14.3 + 8.;
    let font = mono(13., Weight::Regular);
    let g = truncated(ui, name, font, t.c.text_primary, (right - left).max(8.));
    let end = left + g.size().x + 6.;
    let bottom = cy + g.size().y / 2.;
    p.galley(pos2(left, cy - g.size().y / 2.), g, t.c.text_primary);
    if !dir.is_empty() && right - end > 8. {
        let g = truncated(ui, dir, small, t.c.text_dim, right - end);
        p.galley(pos2(end, bottom - g.size().y - 0.5), g, t.c.text_dim);
    }
    let resp = resp
        .on_hover_text(&f.path)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    (resp, picked)
}

/// Collapsible `Checkpoints` list: recent conversation checkpoints, newest
/// first; a click shows what changed since one (read-only).
fn checkpoints(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws_id: &str) {
    let open = s.changes.get(ws_id).is_some_and(|c| c.checkpoints_open);
    ui.add_space(8.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(rect.left() + 14.0, rect.center().y), Vec2::splat(12.0)),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        t.c.text_dim,
    );
    ui.painter().text(
        pos2(rect.left() + 26.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Checkpoints",
        sans(12.0, Weight::Medium),
        t.c.text_muted,
    );
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        let c = s.changes.entry(ws_id.to_string()).or_default();
        c.checkpoints_open = !c.checkpoints_open;
        if c.checkpoints_open {
            c.checkpoints = None;
            s.act(Action::LoadCheckpoints(ws_id.to_string()));
        }
    }
    if !open {
        return;
    }
    // Scoped to the active session: a tab switch reloads it.
    if crate::views::review::checkpoints_stale(s, ws_id) {
        if let Some(c) = s.changes.get_mut(ws_id) {
            c.checkpoints = None;
        }
        s.act(Action::LoadCheckpoints(ws_id.to_string()));
    }
    let list = s.changes.get(ws_id).and_then(|c| c.checkpoints.clone());
    let current = match s.panes.get(ws_id) {
        Some(Pane::Checkpoint(c)) => Some(c.id.clone()),
        Some(Pane::Diff(d)) => match &d.source {
            DiffSource::Checkpoint { id, .. } => Some(id.clone()),
            _ => None,
        },
        _ => None,
    };
    match list {
        None => empty_state(ui, t, "Loading checkpoints…"),
        Some(Err(e)) => empty_state(ui, t, &e),
        Some(Ok(v)) if v.is_empty() => empty_state(ui, t, "No checkpoints yet"),
        Some(Ok(v)) => {
            for cp in v.iter().rev().take(50) {
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::click());
                let sel = current.as_deref() == Some(cp.id.as_str());
                if sel {
                    ui.painter()
                        .rect_filled(rect, radius(t.radii.sm), t.c.selected_bg);
                } else if resp.hovered() {
                    ui.painter()
                        .rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        pos2(rect.left() + 14.0, rect.center().y),
                        Vec2::splat(13.0),
                    ),
                    "history",
                    t.c.text_dim,
                );
                ui.painter().text(
                    pos2(rect.left() + 28.0, rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    format!("Turn {}", cp.turn_index + 1),
                    sans(13.0, Weight::Regular),
                    t.c.text_primary,
                );
                ui.painter().text(
                    pos2(rect.right() - 8.0, rect.center().y),
                    egui::Align2::RIGHT_CENTER,
                    crate::format::format_timestamp_short(&cp.created_at),
                    mono(11.0, Weight::Regular),
                    t.c.text_dim,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    s.act(Action::OpenCheckpoint {
                        workspace_id: ws_id.to_string(),
                        checkpoint: cp.clone(),
                    });
                }
            }
        }
    }
}
