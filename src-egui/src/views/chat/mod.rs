//! Workspace view: the 54px workspace `PanelHeader`, then the 39px tab strip
//! (chats, terminals, files) over the active tab's content: the chat
//! (transcript + composer), a terminal, or a file; diffs keep their own bar.

mod agents_button;
mod archived;
mod body;
pub(crate) mod composer;
pub(crate) use composer::refocus_after;
pub(crate) use composer::{
    dictation_caret, editor_id, focus_end, set_effort, set_model, set_plan_mode, toggle_fast,
    toggle_plan, toggle_thinking,
};
mod composer_extras;
mod edit_card;
mod empty_tabs;
mod hotkey;
pub(crate) mod interactions;
pub(crate) mod model_picker;
mod open_in;
mod pins;
mod queue;
pub(crate) mod rollback;
pub(in crate::views) mod subagents;
mod summary;
pub(crate) use summary::HeaderTotals;
pub(crate) mod tabs;
pub(crate) use tabs::cycle_tab;
pub(crate) use tabs::session_model_label;
pub(crate) mod doc_card;
pub(crate) mod proposal_card;
mod tool_chip;
mod tool_groups;
pub(crate) mod tool_text;
mod transcript;
pub(crate) use transcript::failure::{missing_worktree, recovered as worktree_recovered};
pub(crate) use transcript::sign_in::{Act as SignInAct, card as sign_in_card};
mod workflow;

use egui::{Ui, vec2};

use egui::pos2;

use crate::state::{Action, AppState, Pane};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::panel_header::{WORKSPACE_TITLE_GROWTH, panel_header_sized};
use crate::ui::primitives::truncated;

use super::{Cx, empty_state, workspace_meta};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let Some(ws) = s.selected().cloned() else {
        empty_state(ui, t, "Workspace not found.");
        return;
    };
    header(ui, s, cx, &ws);

    if s.agents.forking.contains(&ws.id) {
        let hint = crate::i18n::tf("chat", "preparing_fork_from", &[("name", &ws.name)]);
        ui.add_space(24.);
        ui.vertical_centered(|ui| {
            ui.spinner();
        });
        empty_state(ui, t, &hint);
        return;
    }

    if ws.status == claudette::model::WorkspaceStatus::Archived {
        archived::show(ui, s, cx, &ws.id);
        return;
    }
    if ws.worktree_path.is_none() {
        empty_state(ui, t, "No worktree");
        return;
    }

    // Dispatch on the pane's kind without cloning it: a `Pane::Diff` owns the
    // whole `FileDiff`, and this runs on every repaint (each scroll frame).
    let file_path = match s.pane(&ws.id) {
        Pane::File { path } => Some(path.clone()),
        _ => None,
    };
    if let Some(path) = file_path {
        // F1: files open as tabs in the same strip as chats and terminals.
        tabs::show(ui, s, cx, &ws.id);
        super::file_viewer::show(ui, s, cx, &ws.id, &path);
        return;
    }
    match s.pane(&ws.id) {
        Pane::File { .. } => {}
        Pane::Diff(_) => {
            if crate::workspace_tabs::current_diff(s, &ws.id).is_some() {
                tabs::show(ui, s, cx, &ws.id);
            }
            super::diff_viewer::show(ui, s, cx, &ws.id);
        }
        Pane::Checkpoint(_) => super::checkpoint_view::show(ui, s, cx, &ws.id),
        Pane::Terminal => {
            tabs::show(ui, s, cx, &ws.id);
            crate::terminal::view::show(ui, s, cx, &ws.id);
        }
        Pane::Chat => {
            tabs::show(ui, s, cx, &ws.id);
            let Some(cs) = s.active_session_id(&ws.id).map(str::to_string) else {
                if s.recent_sessions.contains_key(&ws.id) {
                    empty_tabs::show(ui, s, t, &ws);
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add_space(24.);
                        ui.spinner();
                    });
                }
                return;
            };
            body::show(ui, s, cx, &ws.id, &cs);
        }
    }
}

/// The workspace header: a two-line title block (name over
/// `repo / branch › base` in mono), then the totals line, the "Open in"
/// split button and the right-sidebar toggle.
fn header(ui: &mut Ui, s: &mut AppState, cx: &Cx, ws: &claudette::model::Workspace) {
    let t = cx.t;
    let repo_name = s
        .repo(&ws.repository_id)
        .map(|r| r.name.clone())
        .unwrap_or_default();
    let base = s
        .base_branches
        .get(&ws.repository_id)
        .filter(|b| !b.is_empty())
        .cloned();
    let totals = summary::update(s, &ws.id);
    let link = crate::scm_state::workspace_link(s, ws).cloned();
    let mut follow = false;
    let archived = s.is_archived(&ws.id);
    let toggle_above = super::factory::frame::has_right_toggle(ui.ctx(), s, &ws.id);
    let worktree = ws.worktree_path.clone().filter(|_| !archived);
    panel_header_sized(
        ui,
        t,
        cx.chrome,
        "workspace",
        t.layout.workspace_header_h + WORKSPACE_TITLE_GROWTH,
        |ui| {
            follow = summary::title(ui, t, ws, &repo_name, base.as_deref(), link.as_ref());
        },
        |ui| {
            if !archived && !toggle_above {
                workspace_meta::right_sidebar_toggle(ui, s, t);
            }
            if let Some(path) = worktree.filter(|p| !crate::backend::remote::ids::is_remote(p)) {
                open_in::show(ui, s, t, &path);
            }
            if let Some(line) = totals.as_deref() {
                summary::totals(ui, t, line, link.is_some());
            }
        },
    );
    if follow
        && let Some(link) = link
        && crate::os::clipboard::is_openable_url(&link.url)
    {
        s.act(Action::OpenUrl(link.url));
    }
}

fn title_block(
    ui: &mut Ui,
    t: &ThemeTokens,
    name: &str,
    repo: &str,
    branch: &str,
    base: Option<&str>,
) {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), egui::Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    resp.on_hover_ui(|ui| {
        ui.label(name);
        ui.label(format!("{repo} / {branch}"));
        if let Some(b) = base {
            ui.label(b);
        }
    });
    // `.title`: 15px / 600, line-height 18.
    let title = truncated(
        ui,
        name,
        sans(Type::Title.size(), Weight::SemiBold),
        t.c.text_primary,
        w,
    );
    p.galley(
        pos2(rect.left(), rect.top() + (18.0 - title.size().y) / 2.0),
        title,
        t.c.text_primary,
    );
    // `.branchInfo`: mono 11.5px / 16, gap 4: repo / branch › base.
    let font = mono(Type::Meta.size(), Weight::Regular);
    let y = rect.top() + 18.0 + 8.0;
    let lay = |s: &str, c| ui.fonts_mut(|f| f.layout_no_wrap(s.to_string(), font.clone(), c));
    let mut x = rect.left();
    if !repo.is_empty() && w >= 105. {
        let g = truncated(ui, repo, font.clone(), t.c.text_muted, w * 0.4);
        let gw = g.size().x;
        p.galley(pos2(x, y - g.size().y / 2.0), g, t.c.text_muted);
        x += gw + 4.0;
        let g = lay("/", t.c.text_dim);
        let gw = g.size().x;
        p.galley(pos2(x, y - g.size().y / 2.0), g, t.c.text_dim);
        x += gw + 4.0;
    }
    let tail = base.filter(|_| rect.right() - x >= 70.).map(|b| {
        (
            lay("›", t.c.text_dim),
            truncated(
                ui,
                b,
                font.clone(),
                t.c.text_muted,
                (rect.right() - x) * 0.36,
            ),
        )
    });
    let tail_w = tail
        .as_ref()
        .map(|(a, b)| 4.0 + a.size().x + 4.0 + b.size().x)
        .unwrap_or(0.0);
    let bw = (rect.right() - x - tail_w).max(8.0);
    let g = truncated(ui, branch, font.clone(), t.c.text_muted, bw);
    let gw = g.size().x;
    p.galley(pos2(x, y - g.size().y / 2.0), g, t.c.text_muted);
    x += gw;
    if let Some((arrow, base)) = tail {
        x += 4.0;
        let aw = arrow.size().x;
        p.galley(pos2(x, y - arrow.size().y / 2.0), arrow, t.c.text_dim);
        x += aw + 4.0;
        p.galley(pos2(x, y - base.size().y / 2.0), base, t.c.text_muted);
    }
}
