//! Virtualized workspace file explorer.
mod inline;
mod menu;
mod navigation;
use super::empty_state;
use crate::{
    explorer::Intent,
    i18n::{t as tr, tf},
    state::{Action, AppState, DirNode, Pane},
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, sans},
    },
    ui::{
        icons,
        primitives::{radius, truncated},
        scroll_now,
    },
};
use claudette::model::diff::FileStatus;
use egui::{Id, Rect, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

/// The Files panel: the `Filter files…` input, then the tree.
pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws_id: &str) {
    // Filter box: 8px 8px 4px padding, 28px input.
    let full_w = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(full_w, 8.0 + 28.0 + 4.0), Sense::hover());
    let input = Rect::from_min_size(
        pos2(row.left() + 8.0, row.top() + 8.0),
        vec2(full_w - 16.0, 28.0),
    );
    let id = egui::Id::unique(("files-filter", ws_id));
    let focused = ui.memory(|m| m.has_focus(id));
    ui.painter().rect(
        input,
        radius(t.radii.md),
        t.c.chat_input_bg,
        Stroke::new(
            1.0,
            if focused {
                t.c.focus_ring
            } else {
                t.c.border_subtle
            },
        ),
        egui::StrokeKind::Inside,
    );
    let mut query = s.file_filter.remove(ws_id).unwrap_or_default();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(input.shrink2(vec2(8.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    child.visuals_mut().weak_text_color = Some(t.c.text_faint);
    let resp = child.add(
        egui::TextEdit::singleline(&mut query)
            .event_filter(egui::EventFilter {
                escape: true,
                horizontal_arrows: true,
                ..Default::default()
            })
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(input.width() - 16.0)
            .font(sans(Type::Caption.size(), Weight::Regular))
            .text_color(t.c.text_primary)
            .hint_text(crate::ui::primitives::text_font(
                tr("chat", "files_filter_placeholder"),
                sans(Type::Caption.size(), Weight::Regular),
                t.c.text_faint,
            )),
    );
    resp.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::SearchInput,
            true,
            tr("chat", "files_filter_aria"),
        )
    });
    if resp.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        query.clear();
    }
    let filter = query.trim().to_string();
    if !query.is_empty() {
        s.file_filter.insert(ws_id.to_string(), query.clone());
    }

    files(ui, s, t, ws_id, &filter);
}

/// One visible row of the flattened tree.
struct TreeRow<'a> {
    depth: usize,
    name: &'a str,
    path: &'a str,
    /// `Some(open)` for directories.
    dir: Option<bool>,
}

/// Does `node` hold a file whose path matches the filter?
fn dir_matches(node: &DirNode, q: &str) -> bool {
    node.files.iter().any(|(_, p)| p.to_lowercase().contains(q))
        || node.dirs.iter().any(|d| dir_matches(d, q))
}

/// Flatten the expanded (or filter-matching) part of the tree into rows.
fn flatten<'a>(
    node: &'a DirNode,
    depth: usize,
    expanded: &std::collections::HashSet<String>,
    q: &str,
    edits: Option<&std::collections::HashMap<String, bool>>,
    out: &mut Vec<TreeRow<'a>>,
) {
    let filtering = !q.is_empty();
    for d in &node.dirs {
        if filtering && !dir_matches(d, q) {
            continue;
        }
        // A filter expands every directory on a match path, until the user
        // closes one; the stored expansion stays as it was.
        let open = if filtering {
            edits.and_then(|e| e.get(&d.path)).is_none_or(|open| *open)
        } else {
            expanded.contains(&d.path)
        };
        out.push(TreeRow {
            depth,
            name: &d.name,
            path: &d.path,
            dir: Some(open),
        });
        if open {
            flatten(d, depth + 1, expanded, q, edits, out);
        }
    }
    for (name, path) in &node.files {
        if filtering && !path.to_lowercase().contains(q) {
            continue;
        }
        out.push(TreeRow {
            depth,
            name,
            path,
            dir: None,
        });
    }
}

const TREE_ROW_H: f32 = 26.0;
/// 4px above and below the tree.
const TREE_PAD: f32 = 4.0;

/// Row: 26px (3 + 20 + 3), `padding-left: 8px +
/// depth × 12px`, gap 4: 12px chevron, 14px glyph, 13px name.
#[allow(clippy::too_many_arguments)]
fn tree_row(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    key: &str,
    depth: usize,
    chevron: Option<bool>,
    glyph: &str,
    name: &str,
    selected: bool,
    active: bool,
    badges: &crate::file_tree::Badges,
) -> egui::Response {
    let resp = ui.interact(rect, ui.scope_id().with(("tree-row", key)), Sense::click());
    crate::views::settings::a11y::selectable(&resp, name, selected);
    let hovered = resp.hovered();
    let p = ui.painter();
    if selected || active {
        p.rect_filled(rect, 0.0, t.c.selected_bg);
        if active {
            // The active row has a 2px muted bar on its left.
            p.rect_filled(
                Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
                0.0,
                t.c.text_muted,
            );
        }
    } else if hovered {
        p.rect_filled(rect, 0.0, t.c.hover_bg);
    }
    let (fg, icon_c) = if selected || active {
        (t.c.text_primary, t.c.text_muted)
    } else if hovered {
        (t.c.text_muted, t.c.text_primary)
    } else {
        (t.c.text_muted, t.c.text_dim)
    };
    let right = super::file_badges::row(p, t, badges, key, chevron.is_some(), rect);
    // Keep long paths legible in a narrow rail even at great depths.
    let x = (rect.left() + 8.0 + depth as f32 * 12.0)
        .min(right - 74.0)
        .max(rect.left() + 2.0);
    if let Some(open) = chevron {
        icons::paint(
            p,
            Rect::from_min_size(pos2(x, rect.center().y - 6.0), Vec2::splat(12.0)),
            if open {
                "chevron-down"
            } else {
                "chevron-right"
            },
            icon_c,
        );
    }
    let ix = x + 12.0 + 4.0;
    icons::paint(
        p,
        Rect::from_min_size(pos2(ix, rect.center().y - 7.0), Vec2::splat(14.0)),
        glyph,
        icon_c,
    );
    let nx = ix + 14.0 + 4.0;
    let g = truncated(
        ui,
        name,
        sans(Type::Body.size(), Weight::Regular),
        fg,
        (right - nx).max(1.0),
    );
    if badges
        .files
        .get(key)
        .is_some_and(|e| e.status == FileStatus::Deleted)
    {
        p.hline(
            nx..=nx + g.size().x,
            rect.center().y,
            Stroke::new(1.0, t.c.diff_removed_text),
        );
    }
    ui.painter()
        .galley(pos2(nx, rect.center().y - g.size().y / 2.0), g, fg);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let on_badge = resp.hover_pos().is_some_and(|p| p.x >= right);
    if on_badge && let Some(tip) = super::file_badges::tip(badges, key, chevron.is_some()) {
        resp.on_hover_text(tip)
    } else if chevron.is_none() {
        resp.on_hover_text(key)
    } else {
        resp
    }
}

fn files(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, query: &str) {
    use navigation::Nav;
    let follows = crate::explorer::follows(s);
    if follows
        && let Some(Pane::File { path }) = s.panes.get(ws)
        && s.explorer.unseen(ws, path)
    {
        let path = path.clone();
        crate::explorer::reveal(s, ws, &path);
    }
    let Some(list) = s.file_lists.get(ws) else {
        empty_state(ui, t, tr("modals", "files_no_workspace"));
        return;
    };
    if let Some(message) = &list.refresh_error {
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(12, 6))
            .show(ui, |ui| {
                let text = egui::RichText::new(tf(
                    "modals",
                    "files_refresh_failed",
                    &[("error", message)],
                ))
                .size(12.)
                .color(t.c.text_muted);
                ui.add(egui::Label::new(text).wrap());
            });
    }
    match &list.files {
        None => {
            empty_state(ui, t, tr("modals", "files_loading"));
            return;
        }
        Some(Err(e)) => {
            empty_state(ui, t, &tf("modals", "files_load_failed", &[("error", e)]));
            return;
        }
        _ => {}
    }
    let empty = std::collections::HashSet::new();
    let expanded = s.expanded_dirs.get(ws).unwrap_or(&empty);
    // Off: the tree neither marks nor scrolls to the open file.
    let active = match s.panes.get(ws) {
        Some(Pane::File { path }) if follows => Some(path.as_str()),
        _ => None,
    };
    let mut rows = Vec::new();
    let query_l = query.to_lowercase();
    let edits = s.explorer.filter_edits(ws, query);
    flatten(&list.tree, 0, expanded, &query_l, edits, &mut rows);
    let open_file = active.filter(|p| s.explorer.unseen(ws, p));
    let open_file = open_file.and_then(|p| rows.iter().position(|r| r.path == p));
    if let Some(i) = open_file {
        s.explorer.saw(ws, rows[i].path);
    }
    let tree = Id::unique(("files-tree", ws));
    let area = ui.available_rect_before_wrap();
    let tree_response = ui.interact(area, tree, Sense::focusable_noninteractive());
    let tree_name = crate::i18n::t("modals", "files_tree_aria_label");
    tree_response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tree, true, tree_name));
    let focus = s.explorer.focus.as_deref() == Some(ws);
    if focus {
        // A fast Trash can complete while the previous frame's confirmation
        // still owns the modal layer. Wait until this panel accepts focus.
        if !ui.memory(|m| m.allows_interaction(ui.layer_id())) {
            ui.ctx().request_repaint();
        } else {
            tree_response.request_focus();
            s.explorer.focus = None;
        }
    }
    let busy = s.explorer.busy(ws);
    let edit = s.explorer.edit.as_mut().filter(|e| e.ws == ws);
    let selected = s.selected_file.get(ws).map(String::as_str);
    let mut nav = if edit.is_none() && !busy {
        navigation::get(ui, tree, &s.os.keymap, &rows, selected)
    } else {
        None
    };
    let mut reveal = if focus {
        rows.iter().position(|r| Some(r.path) == selected)
    } else {
        open_file
    };
    if let Some(Nav::Select(i)) = nav {
        reveal = Some(i);
    }
    let mut edit_index = None;
    if let Some(e) = edit.as_ref() {
        if let Some(orig) = &e.original {
            edit_index = rows.iter().position(|r| r.path == orig);
        } else {
            let (i, depth) = rows
                .iter()
                .enumerate()
                .find(|(_, r)| r.path == e.parent)
                .map_or((0, 0), |(i, r)| (i + 1, r.depth + 1));
            rows.insert(
                i,
                TreeRow {
                    depth,
                    name: "",
                    path: "",
                    dir: None,
                },
            );
            edit_index = Some(i);
        }
        if e.focus {
            reveal = edit_index;
        }
    }
    let selected = if let Some(Nav::Select(i)) = nav {
        Some(rows[i].path)
    } else {
        selected
    };
    let mut outcome = inline::Outcome::Keep;
    let mut menu_action = None;
    let mut context_selection = None;
    let mut edit = edit;
    let shortcut = s.os.keymap.effective_of("global.new-tab");
    if rows.is_empty() {
        empty_state(
            ui,
            t,
            if query.is_empty() {
                tr("modals", "files_empty")
            } else {
                tr("chat", "files_filter_no_matches")
            },
        );
    }
    if !rows.is_empty() {
        ui.allocate_ui(area.size(), |ui| {
            let key = egui::Id::unique(("right-files-wheel", ws));
            let area = ScrollArea::vertical()
                .id_salt(("right-files", ws))
                .auto_shrink([false, false]);
            let (area, ahead) = scroll_now::begin(ui, key, area);
            let out = area.show_viewport(ui, |ui, vp| {
                let w = ui.available_width();
                let total = TREE_PAD * 2.0 + rows.len() as f32 * TREE_ROW_H;
                ui.set_min_size(vec2(w, total));
                let origin = ui.min_rect().min;
                let rect_for = |index: usize| {
                    Rect::from_min_size(
                        pos2(origin.x, origin.y + TREE_PAD + index as f32 * TREE_ROW_H),
                        vec2(w, TREE_ROW_H),
                    )
                };
                if let Some(i) = reveal {
                    ui.scroll_to_rect(rect_for(i), None);
                }
                let first = ((vp.min.y - TREE_PAD) / TREE_ROW_H).floor().max(0.0) as usize;
                let last =
                    (((vp.max.y - TREE_PAD) / TREE_ROW_H).ceil().max(0.0) as usize).min(rows.len());
                // Keep an inline editor alive when scrolling to or past it.
                let range = first..last;
                let extra = edit_index.filter(|i| !range.contains(i));
                for i in range.chain(extra) {
                    let row = &rows[i];
                    let rect = rect_for(i);
                    if edit_index == Some(i)
                        && let Some(e) = edit.as_deref_mut()
                    {
                        outcome = inline::draw(ui, t, e, busy, rect, row.depth, row.dir.is_some());
                        continue;
                    }
                    let glyph = match row.dir {
                        Some(true) => "folder-open",
                        Some(false) => "folder",
                        None => crate::ui::file_icons::file_icon(row.name),
                    };
                    let is_active = row.dir.is_none() && active == Some(row.path);
                    let is_selected = !is_active && selected == Some(row.path);
                    let resp = tree_row(
                        ui,
                        t,
                        rect,
                        row.path,
                        row.depth,
                        row.dir,
                        glyph,
                        row.name,
                        is_selected,
                        is_active,
                        &list.badges,
                    );
                    if !busy && edit.is_none() {
                        if resp.clicked() {
                            ui.memory_mut(|m| m.request_focus(tree));
                            nav = Some(Nav::Activate(i));
                        }
                        if resp.secondary_clicked() {
                            context_selection = Some(row.path.to_owned());
                        }
                        let missing = list
                            .badges
                            .files
                            .get(row.path)
                            .is_some_and(|f| f.status == FileStatus::Deleted);
                        if let Some(action) =
                            menu::show(&resp, t, ws, row.path, row.dir.is_some(), missing, shortcut)
                        {
                            menu_action = Some(action);
                        }
                    }
                }
                scroll_now::drawn(ui, ahead);
            });
            scroll_now::end(ui, key, &out);
        });
    }
    if let Some(p) = context_selection {
        s.selected_file.insert(ws.into(), p);
    }
    if let Some(action) = menu_action {
        // The menu's only direct copy is the relative path.
        if let Action::Copy(text) = &action {
            s.explorer
                .expect_copy(text, "files_toast_copied_relative_path");
        }
        s.act(action);
        return;
    }
    if edit.is_some() && edit_index.is_none() {
        // A refresh can remove the row being edited.
        outcome = inline::Outcome::Cancel;
    }
    match outcome {
        inline::Outcome::Submit => {
            s.act(Action::Explorer(Intent::Submit(ws.into())));
            return;
        }
        inline::Outcome::Cancel => {
            s.explorer.edit = None;
            ui.memory_mut(|m| m.request_focus(tree));
        }
        inline::Outcome::Keep => {}
    }
    let Some(nav) = nav else { return };
    let i = match nav {
        Nav::Select(i) | Nav::Activate(i) | Nav::Rename(i) | Nav::Trash(i) => i,
        Nav::Undo => {
            s.act(Action::Explorer(Intent::Undo(ws.into())));
            return;
        }
    };
    let row = &rows[i];
    let path = row.path.to_owned();
    let dir = row.dir.is_some();
    let missing = list
        .badges
        .files
        .get(&path)
        .is_some_and(|f| f.status == FileStatus::Deleted);
    s.selected_file.insert(ws.into(), path.clone());
    match nav {
        Nav::Activate(_) if dir => {
            if query.is_empty() {
                let dirs = s.expanded_dirs.entry(ws.into()).or_default();
                if !dirs.remove(&path) {
                    dirs.insert(path);
                }
            } else {
                let open = row.dir == Some(true);
                s.explorer.set_filtered(ws, query, path, !open);
            }
        }
        Nav::Activate(_) => s.act(list.badges.activation(ws, &path)),
        Nav::Rename(_) if !missing => s.act(Action::Explorer(Intent::Rename {
            ws: ws.into(),
            path,
        })),
        Nav::Trash(_) if !missing => s.act(Action::Explorer(Intent::Trash {
            ws: ws.into(),
            path,
            dir,
        })),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{FileList, View, tests_support::workspace};
    use crate::ui::testing::Stage;
    use claudette::model::diff::{GitFileLayer, GitStatusEntry};
    use egui::Modifiers;

    fn state() -> AppState {
        let paths = ["src/ui/button.rs", "src/ui/card.rs", "zed.rs"].map(String::from);
        let entry = GitStatusEntry {
            status: FileStatus::Modified,
            layer: GitFileLayer::Unstaged,
        };
        let list = FileList {
            tree: DirNode::build(&paths),
            files: Some(Ok(std::sync::Arc::new(crate::file_links::Index::new(
                paths.to_vec(),
            )))),
            badges: crate::file_tree::Badges::new([(paths[0].clone(), entry)].into()),
            ..Default::default()
        };
        AppState {
            selected_workspace: Some("w".into()),
            view: View::Workspace,
            workspaces: vec![workspace("w")],
            file_lists: [("w".to_string(), list)].into(),
            ..Default::default()
        }
    }

    fn open(s: &mut AppState, path: &str) {
        s.open_file_tab("w", path);
        s.panes.insert("w".into(), Pane::File { path: path.into() });
    }

    #[test]
    fn folders_close_under_a_filter_without_touching_the_stored_tree() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = state();
        s.file_filter.insert("w".into(), "ui/".into());
        let mut stage = Stage::new(300., 400.);
        let mut draw = |ui: &mut Ui| show(ui, &mut s, &t, "w");
        stage.frame(vec![], Modifiers::NONE, &mut draw);
        assert!(stage.has("button.rs") && !stage.has("zed.rs"));
        let ui_dir = stage.at("ui").center();
        stage.click(ui_dir, &mut draw);
        stage.frame(vec![], Modifiers::NONE, &mut draw);
        assert!(stage.has("ui") && !stage.has("button.rs"));
        // The mark at the end of the row says what it means.
        let badge = egui::pos2(stage.at("1").center().x, ui_dir.y);
        let moved = egui::Event::PointerMoved(badge);
        stage.frame(vec![moved], Modifiers::NONE, &mut draw);
        for _ in 0..30 {
            stage.frame(vec![], Modifiers::NONE, &mut draw);
        }
        assert!(stage.has("1 changed file"));
        assert!(s.expanded_dirs.get("w").is_none_or(|d| d.is_empty()));
    }

    #[test]
    fn only_the_mark_takes_the_status_colour_and_it_says_what_it_means() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = state();
        let dirs = ["src", "src/ui"].map(String::from);
        s.expanded_dirs.insert("w".into(), dirs.into());
        let mut stage = Stage::new(300., 400.);
        let mut draw = |ui: &mut Ui| show(ui, &mut s, &t, "w");
        stage.frame(vec![], Modifiers::NONE, &mut draw);
        assert_eq!(stage.color("M"), t.c.accent_warning);
        assert_eq!(stage.color("1"), t.c.accent_warning);
        assert_eq!(stage.color("button.rs"), stage.color("card.rs"));
        let mark = stage.at("M").center();
        let moved = egui::Event::PointerMoved(mark);
        stage.frame(vec![moved], Modifiers::NONE, &mut draw);
        for _ in 0..30 {
            stage.frame(vec![], Modifiers::NONE, &mut draw);
        }
        assert!(stage.has("Modified"));
    }

    #[test]
    fn the_reveal_setting_decides_whether_the_tree_follows_the_open_file() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        for on in [true, false] {
            let mut s = state();
            let key = "editor_reveal_active_file_in_tree";
            s.settings.insert(key.into(), on.to_string());
            open(&mut s, "src/ui/card.rs");
            let mut stage = Stage::new(300., 400.);
            stage.frame(vec![], Modifiers::NONE, |ui| show(ui, &mut s, &t, "w"));
            assert_eq!(stage.has("card.rs"), on);
            // Once shown, a folder the user closes stays closed.
            s.expanded_dirs.entry("w".into()).or_default().clear();
            stage.frame(vec![], Modifiers::NONE, |ui| show(ui, &mut s, &t, "w"));
            assert!(!stage.has("card.rs"));
        }
    }
}
