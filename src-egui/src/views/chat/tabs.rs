//! The workspace tab strip: one row of chat
//! sessions, terminals, diffs and open files,
//! then the `+` new-tab button.
//!
//! The strip is transparent over the centre column (`--app-bg`), 39px tall
//! with 34px tabs on its bottom edge. Tabs are flex items capped at 240px
//! that shrink in proportion to their content width when the row overflows,
//! so a narrow pane squeezes names while preserving the icon, model or Git
//! label, change indicators and close slot. A crowded row scrolls before labels disappear.

mod danger;
mod menus;
mod new_chat;
mod rename;
mod strip;

pub use danger::remember as remember_flags;

use super::hotkey;
use crate::ui::chrome::ControlHint;
use crate::workspace_tabs::{CloseTabs, DiffTab, Tab};

use egui::{Galley, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

use crate::state::{Action, AppState, Pane};
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};
use crate::views::Cx;

use crate::ui::tab_strip::{
    ADD_INSET, ADD_RESERVE, CLOSE, GAP, ICON, PAD_X, TAB_GAP, TAB_H, TAB_MAX_W, add_button,
    add_control, flex_shrink, tab_surface,
};
const MODEL_MAX_W: f32 = 88.0;

/// Labels for the composer's model ids.
pub fn model_label(id: &str) -> Option<&'static str> {
    crate::claude_models::get(if id == "fable" {
        "claude-fable-5-2"
    } else {
        id
    })
    .map(|m| m.label)
}

/// Tab and dashboard labels share live composer state and persisted defaults.
/// Build the provider registry at most once per group of visible labels.
pub(crate) fn session_model_label(
    s: &AppState,
    session: &str,
    models: &std::cell::OnceCell<Vec<super::model_picker::PickerModel>>,
) -> Option<String> {
    let saved;
    let opts = if let Some(composer) = s.composers.get(session) {
        &composer.options
    } else {
        saved = crate::backend::TurnOptions::for_composer(&s.settings, session);
        &saved
    };
    opts.model.as_deref().and_then(|id| {
        if matches!(opts.backend_id.as_deref(), None | Some("anthropic"))
            && let Some(label) = model_label(id)
        {
            return Some(label.to_owned());
        }
        let registry = models
            .get_or_init(|| super::model_picker::registry(&s.agents.backends, s.agents.gates));
        super::model_picker::find(registry, Some(id), opts.backend_id.as_deref())
            .map(|m| m.label.clone())
    })
}

enum Kind {
    Chat {
        id: String,
        state: AgentState,
        model: Option<String>,
    },
    Terminal {
        id: i64,
        running: bool,
        osc_title: String,
        status: Option<String>,
        stop_job: Option<usize>,
    },
    Diff {
        tab: DiffTab,
        deleted: bool,
    },
    File {
        path: String,
        /// Unsaved edits: an accent dot after the name.
        dirty: bool,
        external: bool,
        git: Option<claudette::model::diff::GitStatusEntry>,
    },
}

struct Entry {
    kind: Kind,
    name: String,
    active: bool,
}

impl Entry {
    /// The close button's label key, by kind.
    fn close_key(&self) -> &'static str {
        match self.kind {
            Kind::Chat { .. } => "session_close",
            Kind::Terminal { .. } => "session_close_terminal",
            Kind::Diff { .. } => "session_close_diff",
            Kind::File { .. } => "session_close_file",
        }
    }

    fn key(&self) -> Tab {
        match &self.kind {
            Kind::Chat { id, .. } => Tab::Session {
                session_id: id.clone(),
            },
            Kind::Terminal { id, .. } => Tab::Terminal {
                terminal_tab_id: *id,
            },
            Kind::File { path, .. } => Tab::File { path: path.clone() },
            Kind::Diff { tab, .. } => Tab::Diff(tab.clone()),
        }
    }
}

fn entries(s: &AppState, workspace_id: &str) -> Vec<Entry> {
    let pane = s.pane(workspace_id);
    let terminal_view = matches!(pane, Pane::Terminal);
    let file_view = match pane {
        Pane::File { path, .. } => Some(path.as_str()),
        _ => None,
    };
    let archived = s.is_archived(workspace_id);
    let chat_view = archived || matches!(pane, Pane::Chat);
    let active_chat = s.active_session_id(workspace_id);
    let changes = s.changes.get(workspace_id).filter(|c| c.staged.is_some());
    let listing = s.file_lists.get(workspace_id);
    let statuses = match (changes, listing) {
        (Some(c), Some(l)) if l.refreshed > c.refreshed => Some(&l.badges.files),
        (Some(c), _) => Some(&c.tab_status),
        (_, l) => l.map(|l| &l.badges.files),
    };
    let mut out = Vec::new();
    let models = std::cell::OnceCell::new();
    for c in s.sessions.get(workspace_id).into_iter().flatten() {
        let model = session_model_label(s, &c.id, &models);
        out.push(Entry {
            kind: Kind::Chat {
                id: c.id.clone(),
                state: s.session_state(&c.id),
                model,
            },
            name: c.name.clone(),
            active: chat_view && active_chat == Some(c.id.as_str()),
        });
    }
    if archived {
        return out;
    }
    let active_term = terminal_view
        .then(|| s.terminals.active_tab_id(workspace_id))
        .flatten();
    for tab in s.terminals.workspace_tabs(workspace_id) {
        let running = tab.tree.leaf_ids().iter().any(|p| {
            s.terminals
                .panes
                .get(p)
                .is_some_and(|p| p.running.is_some())
        });
        // The shell's OSC 0/2 title (e.g. `vim README.md`) as the tooltip.
        let osc_title = s
            .terminals
            .panes
            .get(&tab.active_pane)
            .map(|p| p.engine.title())
            .unwrap_or_default();
        out.push(Entry {
            kind: Kind::Terminal {
                id: tab.tab.id,
                running,
                osc_title: tab.tab.task_summary.clone().unwrap_or(osc_title),
                status: tab.tab.task_status.clone(),
                stop_job: s.terminals.jobs.iter().position(|job| {
                    job.workspace_id == workspace_id
                        && job.task.is_some()
                        && job.task == tab.tab.agent_task_id
                        && Some(&job.chat_session_id) == tab.tab.agent_chat_session_id.as_ref()
                }),
            },
            name: tab.tab.title.clone(),
            active: active_term == Some(tab.tab.id),
        });
    }
    let current = crate::workspace_tabs::current_diff(s, workspace_id);
    for tab in s
        .tabs
        .get(workspace_id)
        .into_iter()
        .flat_map(|tabs| &tabs.diffs)
    {
        let deleted = statuses
            .and_then(|map| map.get(&tab.path))
            .is_some_and(|e| matches!(e.status, claudette::model::diff::FileStatus::Deleted));
        out.push(Entry {
            kind: Kind::Diff {
                tab: tab.clone(),
                deleted,
            },
            active: current.as_ref() == Some(tab),
            name: tab.path.rsplit('/').next().unwrap_or(&tab.path).to_string(),
        });
    }
    for path in s.file_tabs.get(workspace_id).into_iter().flatten() {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let doc = s.docs.get(&crate::editor::key(workspace_id, path));
        out.push(Entry {
            kind: Kind::File {
                path: path.clone(),
                dirty: doc.is_some_and(|d| d.is_dirty()),
                external: doc.is_some_and(|d| d.externally_changed),
                git: statuses.and_then(|map| map.get(path)).cloned(),
            },
            active: file_view == Some(path.as_str()),
            name,
        });
    }
    if let Some(tabs) = s
        .tabs
        .get(workspace_id)
        .filter(|tabs| !tabs.order.is_empty())
    {
        let ranks: std::collections::HashMap<_, _> =
            tabs.order.iter().enumerate().map(|(i, t)| (t, i)).collect();
        out.sort_by_cached_key(|e| ranks.get(&e.key()).copied().unwrap_or(usize::MAX));
    }
    out
}

pub(crate) fn cycle_tab(s: &mut AppState, ws: &str, forward: bool) {
    let list = entries(s, ws);
    if list.len() < 2 {
        return;
    }
    let index = match list.iter().position(|e| e.active) {
        Some(i) if forward => (i + 1) % list.len(),
        Some(i) => (i + list.len() - 1) % list.len(),
        None if forward => 0,
        None => list.len() - 1,
    };
    list[index].key().select(s, ws);
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, workspace_id: &str) {
    let t = cx.t;
    let h = t.layout.tab_bar_h;
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    // Transparent bar: the frame clear is `--app-bg`.
    let base_painter = ui.painter().clone();

    let archived = s.is_archived(workspace_id);
    let list = entries(s, workspace_id);
    let name_font = sans(Type::Body.size(), Weight::Medium);
    let model_font = mono(Type::Micro.size(), Weight::Regular);
    // Content widths: name galleys (unbounded) and the fixed parts.
    let mut basis = Vec::with_capacity(list.len());
    let mut weights = Vec::with_capacity(list.len());
    let mut mins = Vec::with_capacity(list.len());
    let status_font = mono(Type::Caption.size(), Weight::Regular);
    let danger = danger::active(s, workspace_id);
    let badge = |e: &Entry| {
        if danger && matches!(e.kind, Kind::Chat { .. }) {
            ICON + GAP
        } else {
            0.0
        }
    };
    for e in &list {
        let name_w = ui
            .fonts_mut(|f| f.layout_no_wrap(e.name.clone(), name_font.clone(), t.c.text_primary))
            .size()
            .x;
        let mw = match &e.kind {
            Kind::File { git: Some(_), .. } => 14.0,
            Kind::Chat { model: Some(m), .. } => {
                truncated(ui, m, model_font.clone(), t.c.text_dim, MODEL_MAX_W)
                    .size()
                    .x
            }
            Kind::Terminal {
                status: Some(status),
                ..
            } => {
                ui.fonts_mut(|f| {
                    f.layout_no_wrap(status.clone(), status_font.clone(), t.c.text_muted)
                })
                .size()
                .x
            }
            _ => 0.0,
        };
        let stop = if matches!(
            e.kind,
            Kind::Terminal {
                stop_job: Some(_),
                ..
            }
        ) {
            GAP + CLOSE
        } else {
            0.0
        };
        let dots = if let Kind::File {
            dirty, external, ..
        } = e.kind
        {
            (if dirty { 12.0 } else { 0.0 }) + (if external { 13.0 } else { 0.0 })
        } else {
            0.0
        };
        let fixed = dots
            + badge(e)
            + stop
            + PAD_X
            + ICON
            + GAP
            + if mw > 0.0 { GAP + mw } else { 0.0 }
            + GAP
            + CLOSE
            + PAD_X;
        basis.push((fixed + name_w).min(TAB_MAX_W));
        weights.push(fixed + name_w);
        mins.push(fixed);
    }
    let gaps = TAB_GAP * list.len().saturating_sub(1) as f32;
    let reserve = if archived { ADD_INSET } else { ADD_RESERVE };
    let avail = (bar.width() - gaps - reserve).max(0.0);
    let floors: Vec<_> = basis
        .iter()
        .zip(&mins)
        .zip(&list)
        .map(|((b, m), e)| {
            // Keep the distinguishing number in "Terminal 12" visible.
            let name = if matches!(e.kind, Kind::Terminal { .. })
                && e.name.ends_with(|c: char| c.is_ascii_digit())
            {
                82.0
            } else {
                58.0
            };
            b.min(m + name)
        })
        .collect();
    let widths = flex_shrink(&basis, &weights, &floors, avail);
    let mut row = strip::workspace(ui, cx, workspace_id, bar, &list, &widths, reserve);
    let old_clip = ui.clip_rect();
    ui.set_clip_rect(row.label_clip(&widths).intersect(old_clip));
    let painter = ui.painter().clone();
    let mut x = row.x;
    let mut clicked = row.select;
    let mut closed: Option<usize> = None;
    let mut rename = if archived {
        rename::Editing::default()
    } else {
        rename::Editing::load(ui, workspace_id)
    };
    if list.iter().enumerate().any(|(i, e)| {
        e.active
            && matches!(e.kind, Kind::Terminal { .. })
            && ui.memory(|m| m.has_focus(row.ids[i]))
    }) {
        s.terminals.focus_request = None;
    }
    for (i, e) in list.iter().enumerate() {
        let w = widths[i];
        let rect = Rect::from_min_size(pos2(x, bar.bottom() - TAB_H), vec2(w, TAB_H));
        x += w + TAB_GAP;
        let key = e.key();
        let resp = row.response(ui, cx, i, rect);
        let resp = match &e.kind {
            Kind::Terminal { osc_title, .. } if !osc_title.is_empty() => {
                resp.control_hint(osc_title.as_str())
            }
            Kind::File { path, .. } => resp.control_hint(path.as_str()),
            Kind::Diff { tab, .. } => resp.control_hint(match tab.layer {
                Some(layer) => format!("{} ({})", tab.path, layer.as_str()),
                None => tab.path.clone(),
            }),
            _ if weights[i] > w + 0.1 => resp.control_hint(&e.name),
            _ => resp,
        };
        let hovered = resp.hovered();
        let fg = if e.active || hovered {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        tab_surface(&painter, t, rect, e.active, hovered);
        let clip = painter.with_clip_rect(rect.intersect(bar));
        // Leading icon (14×14 box).
        let ir = Rect::from_min_size(
            pos2(rect.left() + PAD_X, rect.center().y - ICON / 2.0),
            Vec2::splat(ICON),
        );
        let icon_fg = if e.active {
            fg
        } else {
            fg.gamma_multiply(0.75)
        };
        match &e.kind {
            Kind::Chat { state, .. } => {
                let side = GlyphSize::X1.side();
                let gr = Rect::from_center_size(ir.center(), Vec2::splat(side));
                agent_status::paint(ui, gr, t, *state, GlyphSize::X1, true);
            }
            Kind::Terminal { .. } => icons::paint(&clip, ir, "terminal", icon_fg),
            Kind::Diff { tab, .. } => {
                icons::paint(&clip, ir, "file-diff", icon_fg);
                if tab.layer == Some(crate::backend::Layer::Staged) {
                    let mark = ir.right_bottom() - vec2(0.5, 0.5);
                    clip.circle_filled(mark, 4.0, t.c.app_bg);
                    clip.circle_filled(mark, 2.7, t.c.diff_added_text);
                }
            }
            Kind::File { .. } => icons::paint(
                &clip,
                ir,
                crate::ui::file_icons::file_icon(&e.name),
                icon_fg,
            ),
        }
        let mut name_x = ir.right() + GAP;
        if badge(e) > 0.0 {
            let mark = ir.translate(vec2(ICON + GAP, 0.0));
            icons::paint(&clip, mark, "trust", t.c.diff_removed_text);
            let tip = crate::i18n::t("settings", "claude_flags_tab_badge_tooltip");
            ui.interact(
                mark,
                ui.scope_id().with(("tab-danger", &key)),
                Sense::hover(),
            )
            .control_hint(tip);
            name_x += badge(e);
        }
        // Name squeezed into whatever the flex pass left it.
        let name_w = (w - mins[i]).max(0.0);
        let mut reload = false;
        if rename.matches(e) {
            rename.show(ui, s, cx, workspace_id, rect, e);
        } else if name_w >= 16.0 {
            let g: Arc<Galley> = truncated(ui, &e.name, name_font.clone(), fg, name_w);
            let gw = g.size().x;
            clip.galley(pos2(name_x, rect.center().y - g.size().y / 2.0), g, fg);
            if let Kind::File {
                path,
                dirty,
                external,
                git,
            } = &e.kind
            {
                let mut right = name_x + gw.min(name_w);
                let y = rect.center().y;
                if *dirty {
                    let dot = pos2(right + 9.0, y);
                    clip.circle_filled(dot, 3.0, t.c.accent_primary);
                    ui.interact(
                        Rect::from_center_size(dot, Vec2::splat(8.0)),
                        ui.scope_id().with(("tab-dirty", &key)),
                        Sense::hover(),
                    )
                    .widget_info(|| {
                        let name = crate::i18n::t("chat", "file_dirty_aria");
                        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
                    });
                    right += 12.0;
                }
                if *external {
                    let center = pos2(right + 9.5, y);
                    let hit = Rect::from_center_size(center, vec2(15.0, 20.0));
                    let ring = ui.interact(
                        hit,
                        ui.scope_id().with(("reload-from-disk", &key)),
                        Sense::click(),
                    );
                    ring.widget_info(|| {
                        let name = crate::i18n::t("chat", "file_external_change_reload_aria");
                        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
                    });
                    let ring = ring
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .control_hint(crate::i18n::t(
                            "chat",
                            "file_external_change_reload_tooltip",
                        ));
                    if ring.hovered() || ring.has_focus() {
                        clip.rect_filled(hit, 3.0, t.c.hover_bg);
                    }
                    clip.circle_stroke(center, 3.0, Stroke::new(1.5, t.c.tool_task));
                    if ring.clicked() {
                        reload = true;
                        crate::editor::revert(s, workspace_id, path);
                    }
                    right += 13.0;
                }
                if let Some(git) = git {
                    let at = pos2(right + GAP + 7.0, y);
                    crate::views::file_badges::Mark::new(t, git).show(&clip, at);
                    if let claudette::model::diff::FileStatus::Renamed { from } = &git.status {
                        let tip =
                            crate::i18n::tf("chat", "file_tab_renamed_from", &[("from", from)]);
                        let badge = ui.interact(
                            Rect::from_center_size(at, vec2(14.0, 16.0)),
                            ui.scope_id().with(("tab-renamed", &key)),
                            Sense::hover(),
                        );
                        badge.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Label, true, &tip)
                        });
                        badge.control_hint(tip);
                    }
                }
            }
        } else if name_w >= 1.0 {
            // Narrower than a glyph plus "…": WebKit clips the text box.
            let g = ui.fonts_mut(|f| f.layout_no_wrap(e.name.clone(), name_font.clone(), fg));
            let name_clip =
                Rect::from_min_size(pos2(name_x, rect.top()), vec2(name_w, rect.height()));
            clip.with_clip_rect(name_clip.intersect(rect)).galley(
                pos2(name_x, rect.center().y - g.size().y / 2.0),
                g,
                fg,
            );
        }
        if !rename.matches(e)
            && let Kind::Chat { model: Some(m), .. } = &e.kind
        {
            let g = truncated(ui, m, model_font.clone(), t.c.text_dim, MODEL_MAX_W);
            clip.galley(
                pos2(name_x + name_w + GAP, rect.center().y - g.size().y * 0.5),
                g,
                t.c.text_dim,
            );
        }
        if let Kind::Terminal {
            status: Some(status),
            stop_job,
            ..
        } = &e.kind
        {
            clip.text(
                pos2(name_x + name_w + GAP, rect.center().y),
                egui::Align2::LEFT_CENTER,
                status,
                status_font.clone(),
                t.c.text_muted,
            );
            if let Some(index) = stop_job {
                let stop = Rect::from_min_size(
                    pos2(
                        rect.right() - PAD_X - 2.0 * CLOSE - GAP,
                        rect.center().y - CLOSE / 2.0,
                    ),
                    Vec2::splat(CLOSE),
                );
                if hovered || ui.rect_contains_pointer(stop) {
                    let response =
                        ui.interact(stop, ui.scope_id().with(("tab-stop", &key)), Sense::click());
                    let color = if response.hovered() {
                        clip.rect_filled(stop, radius(3.0), t.c.hover_bg);
                        t.c.text_primary
                    } else {
                        t.c.text_dim
                    };
                    icons::paint(&clip, stop.shrink(1.0), "stop", color);
                    if response
                        .control_hint(crate::i18n::t("common", "terminal_stop_background_task"))
                        .clicked()
                        && let Some(job) = s.terminals.jobs.get(*index).cloned()
                    {
                        crate::terminal::actions::confirm_stop(s, &job);
                    }
                }
            }
        }
        if let Kind::Terminal { running: true, .. } = &e.kind {
            clip.circle_filled(
                pos2(rect.right() - 7.0, rect.top() + 7.0),
                2.5,
                t.c.accent_primary,
            );
        }
        // Close button: reserved 16px slot, visible on hover only.
        let can_close = !archived && !rename.matches(e);
        let cr = Rect::from_min_size(
            pos2(rect.right() - PAD_X - CLOSE, rect.center().y - CLOSE / 2.0),
            Vec2::splat(CLOSE),
        );
        if can_close && (hovered || ui.rect_contains_pointer(cr)) {
            let close = ui.interact(cr, ui.scope_id().with(("tab-close", &key)), Sense::click());
            if close.hovered() {
                clip.rect_filled(cr, radius(3.0), t.c.hover_bg);
            }
            let cfg = if close.hovered() {
                t.c.text_primary
            } else {
                t.c.text_dim
            };
            icons::paint(&clip, cr.shrink(1.0), "close", cfg);
            let label = crate::i18n::t("chat", e.close_key());
            let tip = if e.active {
                hotkey::label(s, label, "global.close-tab")
            } else {
                label.to_string()
            };
            close.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            if close.control_hint(tip).clicked() {
                closed = Some(i);
            }
        }
        if can_close && resp.middle_clicked() {
            closed = Some(i);
        }
        let mut start = false;
        if !archived {
            crate::ui::menu::context(&resp, t, |ui| {
                start = menus::show(ui, s, t, workspace_id, &list, i);
            });
        }
        if !archived
            && !rename.matches(e)
            && (start
                || matches!(e.kind, Kind::Chat { .. })
                    && (resp.double_clicked()
                        || (resp.has_focus()
                            && ui.input_mut(|input| {
                                input.consume_key(egui::Modifiers::NONE, egui::Key::F2)
                            }))))
        {
            rename.start(e);
            ui.ctx().request_repaint();
        } else if !rename.matches(e) && !reload && closed != Some(i) && resp.clicked() {
            if !matches!(e.kind, Kind::Terminal { .. }) {
                resp.request_focus();
            }
            if matches!(e.kind, Kind::Terminal { .. }) || !e.active {
                clicked = Some(i);
            }
        }
    }
    rename.store(ui, workspace_id);
    if !archived {
        row.drag(ui, cx, s, workspace_id, &list, &widths);
    }
    ui.set_clip_rect(old_clip);
    if archived {
        if let Some(i) = clicked {
            list[i].key().select(s, workspace_id);
        }
        return;
    }
    let painter = base_painter;

    // The + button: searchable openers, agents and prompts.
    let add = add_button(bar, x - TAB_GAP, row.limit > 0.0);
    let add_resp = add_control(ui, t, &painter, add, ui.scope_id().with("tab-add"));
    let label = crate::i18n::t("chat", "session_new");
    add_resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    new_chat::show(ui, s, t, workspace_id, &add_resp);
    // No tooltip over the open menu's search field.
    if !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&add_resp)) {
        add_resp.control_hint(hotkey::label(s, label, "global.new-tab"));
    }

    if let Some(i) = closed {
        s.act(Action::CloseTabs(CloseTabs::new(
            workspace_id,
            vec![list[i].key()],
        )));
    } else if let Some(i) = clicked {
        list[i].key().select(s, workspace_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_tab_always_clears_the_divider_with_and_without_paging() {
        for width in [1180., 410., 292., 184., 291.5, 410., 1180.] {
            let bar = Rect::from_min_size(pos2(210., 54.), vec2(width, 39.));
            let short = bar.left() + 64.;
            assert_eq!(add_button(bar, short, false).left() - short, 6.);
            for overflow in [true, false] {
                let add = add_button(bar, bar.right() - 28., overflow);
                assert_eq!(add.size(), Vec2::splat(24.));
                assert_eq!(bar.right() - add.right(), 8.);
                assert_eq!(bar.bottom() - add.bottom(), 5.);
            }
        }
    }

    #[test]
    fn close_buttons_are_named_for_their_tab_kind() {
        let entry = |kind| Entry {
            kind,
            name: String::new(),
            active: false,
        };
        let file = entry(Kind::File {
            path: "a".into(),
            dirty: false,
            external: false,
            git: None,
        });
        assert_eq!(crate::i18n::t("chat", file.close_key()), "Close file");
    }

    #[test]
    fn no_shrink_when_it_fits() {
        assert_eq!(
            flex_shrink(&[100.0, 50.0], &[100.0, 50.0], &[60.0, 40.0], 200.0),
            vec![100.0, 50.0]
        );
    }

    #[test]
    fn shrinks_by_basis_share() {
        let w = flex_shrink(&[200.0, 100.0], &[200.0, 100.0], &[0.0, 0.0], 150.0);
        assert!(
            (w[0] - 100.0).abs() < 0.01 && (w[1] - 50.0).abs() < 0.01,
            "{w:?}"
        );
    }

    #[test]
    fn floors_freeze_and_others_absorb() {
        let w = flex_shrink(&[200.0, 100.0], &[200.0, 100.0], &[0.0, 90.0], 200.0);
        assert!((w[1] - 90.0).abs() < 0.01, "{w:?}");
        assert!((w[0] - 110.0).abs() < 0.01, "{w:?}");
    }

    #[test]
    fn restored_tab_uses_the_saved_provider_before_the_composer_opens() {
        let mut s = AppState::default();
        s.sessions.insert(
            "w".into(),
            vec![crate::state::tests_support::session("c", "w")],
        );
        s.agents.backends =
            vec![claudette::agent_backend::AgentBackendConfig::builtin_codex_native()];
        s.agents.gates = Some(crate::backend::BackendGates {
            alternative: false,
            codex: true,
            antigravity: false,
        });
        s.settings.insert("model_provider:c".into(), "codex".into());
        s.settings.insert("model:c".into(), "gpt-6-luna".into());
        let items = entries(&s, "w");
        let Kind::Chat { model, .. } = &items[0].kind else {
            panic!("missing chat")
        };
        assert_eq!(model.as_deref(), Some("GPT-6 Luna"));
    }

    #[test]
    fn model_labels_match_registry() {
        assert_eq!(model_label("opus"), Some("Opus 5.6"));
        assert_eq!(model_label("sonnet"), Some("Sonnet 5.6"));
        assert_eq!(model_label("claude-opus-5-5"), Some("Opus 5.5"));
        assert_eq!(model_label("claude-sonnet-5-5"), Some("Sonnet 5.5"));
        assert_eq!(model_label("unknown"), None);
    }
}
