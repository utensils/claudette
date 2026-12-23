//! A terminal tab's body: its split-pane tree laid out in the center pane,
//! 4px draggable dividers, and the Cmd+F search bar.

use egui::{CornerRadius, CursorIcon, Id, Sense, Stroke, StrokeKind, Ui};

use super::pane_tree::{SplitDirection, ratio_for_pointer};
use super::{SearchState, TermAction, overlays, search, widget};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::views::Cx;

/// Divider thickness between panes.
const GAP: f32 = 4.0;
/// The pane tree sits 8px inside the terminal
/// area, which keeps `--terminal-bg` around it.
const INSET: f32 = 8.0;

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, ws: &str) {
    let t = cx.t;
    let Some(tab_id) = s.terminals.active_tab_id(ws) else {
        let hint = s.environment.hint(ws);
        crate::views::empty_state(
            ui,
            t,
            hint.as_deref()
                .unwrap_or("No terminal. Press ⌘J to open one."),
        );
        return;
    };
    for a in show_tab(
        ui,
        t,
        &mut s.terminals,
        &s.os.keymap,
        ws,
        tab_id,
        Some(&s.environment),
    ) {
        s.act(Action::Terminal(a));
    }
}

/// Render one tab. The caller routes actions to its local or paired session.
pub(crate) fn show_tab(
    ui: &mut Ui,
    t: &ThemeTokens,
    terminals: &mut super::Terminals,
    keymap: &crate::keymap::Keymap,
    ws: &str,
    tab_id: i64,
    environment: Option<&crate::env_state::State>,
) -> Vec<TermAction> {
    let rect = ui.available_rect_before_wrap();
    ui.allocate_rect(rect, Sense::hover());
    let Some((tree, active_pane)) = terminals
        .tab(ws, tab_id)
        .map(|tab| (tab.tree.clone(), tab.active_pane))
    else {
        return Vec::new();
    };
    ui.painter().rect_filled(rect, 0.0, t.c.terminal_bg);
    let body = overlays::env_banner(ui, t, rect, environment, ws);
    let (leaves, dividers) = tree.layout(body.shrink(INSET), GAP);
    let multi = leaves.len() > 1;
    let font_size = terminals.font_size();
    let focus_request = terminals.focus_request.take();
    let mut new_active = None;
    let mut actions = Vec::new();

    for (pane_id, pane_rect) in &leaves {
        let Some(pane) = terminals.panes.get_mut(pane_id) else {
            continue;
        };
        let frame = ui.ctx().cumulative_frame_nr();
        if pane
            .search
            .as_ref()
            .is_some_and(|st| st.abandoned(frame, *pane_id == active_pane))
        {
            pane.search = None;
        }
        let (hits, active_hit) = pane
            .search
            .as_ref()
            .map(|st| (st.matches.clone(), Some(st.active)))
            .unwrap_or_default();
        let search_open = pane.search.is_some();
        let focus_now = focus_request == Some(*pane_id) && !search_open;
        let out = widget::show(
            ui,
            t,
            pane,
            *pane_rect,
            &widget::PaneFrame {
                keymap,
                font_size,
                focus_now,
                hits: &hits,
                active_hit,
            },
        );
        if let Some(error) = pane.spawn_error()
            && overlays::spawn_error(ui, t, *pane_id, *pane_rect, error)
        {
            actions.push(TermAction::Retry(*pane_id));
        }
        if out.focused {
            terminals.keyboard_focus = Some(*pane_id);
        }
        if out.clicked || out.focused {
            new_active.get_or_insert(*pane_id);
        }
        if out.open_search {
            let pane = terminals.panes.get_mut(pane_id).expect("pane exists");
            let query = &terminals.search_query;
            let st = pane
                .search
                .get_or_insert_with(|| SearchState::new(query.clone()));
            st.just_opened = true;
        }
        actions.extend(out.actions);
        if let Some((dx, dy)) = out.focus_dir
            && let Some(next) = super::pane_tree::PaneNode::neighbor(&leaves, *pane_id, dx, dy)
        {
            terminals.focus_request = Some(next);
            new_active = Some(next);
        }
        if multi && *pane_id == active_pane {
            let color = if out.focused {
                t.c.focus_ring
            } else {
                t.c.border_subtle
            };
            ui.painter().rect_stroke(
                *pane_rect,
                CornerRadius::ZERO,
                Stroke::new(1.0, color),
                StrokeKind::Inside,
            );
        }
    }

    // Dividers.
    for d in &dividers {
        let hit = d.line.expand(2.0);
        let resp = ui.interact(hit, Id::unique(("pane-divider", d.split_id)), Sense::DRAG);
        let live = resp.hovered() || resp.dragged();
        ui.painter().rect_filled(
            d.line,
            0.0,
            if live {
                t.c.accent_primary
            } else {
                t.c.sidebar_border
            },
        );
        if live {
            ui.ctx().set_cursor_icon(match d.direction {
                SplitDirection::Horizontal => CursorIcon::ResizeHorizontal,
                SplitDirection::Vertical => CursorIcon::ResizeVertical,
            });
        }
        // A quick drag can end in the same frame as its final motion.
        // Save the press owner until release, including outside the handle.
        let grab = resp.id.with("grab");
        let mut held = ui.data(|data| data.get_temp::<bool>(grab).unwrap_or(false));
        let mut target = None;
        for (pos, pressed) in ui.input(|i| widget::primary_transitions(&i.events)) {
            if pressed {
                held = hit.contains(pos) && ui.ctx().layer_id_at(pos) == Some(resp.layer_id);
            } else if held {
                target = Some(pos);
                held = false;
            }
        }
        if held {
            held = ui.input(|i| i.pointer.primary_down());
            if held {
                target = ui.input(|i| i.pointer.interact_pos());
            }
        }
        ui.data_mut(|data| data.insert_temp(grab, held));
        if let Some(p) = target
            && let Some(tab) = terminals.tab_mut(ws, tab_id)
        {
            tab.tree.set_ratio(d.split_id, ratio_for_pointer(d, p));
            ui.ctx().request_repaint();
        }
    }

    if let Some(pane) = new_active
        && pane != active_pane
    {
        actions.insert(
            0,
            TermAction::FocusPane {
                workspace_id: ws.to_string(),
                tab_id,
                pane,
            },
        );
    }

    // Search bar over the active pane.
    if let Some((_, pane_rect)) = leaves.iter().find(|(id, _)| *id == active_pane) {
        search::show(ui, terminals, t, active_pane, *pane_rect);
    }
    actions
}
