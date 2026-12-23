//! A checkpoint's "changes since" summary in the center pane: which files
//! differ between the checkpoint's snapshot and the worktree now (with
//! `+added −removed`), each opening in the diff viewer, plus "Restore files
//! only" and "Restore files & chat" (`backend::rollback`). Viewing is
//! read-only; only a restore (behind a confirmation) writes.

use egui::{ScrollArea, Sense, Ui, pos2, vec2};

use crate::format::format_churn;
use crate::state::{Action, AppState, Pane};
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, label, loading_label, radius, text, text_font, truncated};

use super::file_viewer::path_bar;
use super::right_sidebar::status_mark;
use super::{Cx, empty_state};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, workspace_id: &str) {
    let t = cx.t;
    let Some(Pane::Checkpoint(cp)) = s.panes.get(workspace_id) else {
        return;
    };
    let cp = (**cp).clone();
    let running = s.live.values().any(|l| l.workspace_id == workspace_id);
    let title = format!("Checkpoint · turn {}", cp.turn + 1);
    let chat_session = crate::views::review::rollback_session(s, workspace_id, &cp);
    let mut restore = None;
    let closed = path_bar(ui, t, "history", &title, |ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let hover = |hint: &'static str| {
            if running {
                "Stop the running agent first"
            } else {
                hint
            }
        };
        if Button::new("Restore files only…")
            .small()
            .enabled(!running)
            .show(ui, t)
            .on_hover_text(hover(
                "Put every file back the way it was at this checkpoint; keep the conversation",
            ))
            .clicked()
        {
            restore = Some(None);
        }
        if Button::new("Restore files & chat…")
            .small()
            .icon("reset")
            .enabled(!running && chat_session.is_some())
            .show(ui, t)
            .on_hover_text(hover(
                "Put every file back and delete the conversation after this checkpoint",
            ))
            .clicked()
        {
            restore = Some(chat_session.clone());
        }
        label(
            ui,
            text_font(
                crate::format::format_timestamp_short(&cp.created_at),
                mono(12.0, Weight::Regular),
                t.c.text_dim,
            ),
        );
    });
    if closed {
        s.act(Action::ClosePane(workspace_id.to_string()));
    }
    if let Some(chat_session_id) = restore {
        s.act(Action::RestoreCheckpoint {
            workspace_id: workspace_id.to_string(),
            checkpoint_id: cp.id.clone(),
            turn: cp.turn,
            chat_session_id,
            confirmed: false,
        });
    }
    let files = match &cp.summary {
        None => {
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                ui.add_space(20.0);
                loading_label(
                    ui,
                    t,
                    "Comparing with the worktree",
                    std::time::Instant::now(),
                );
            });
            return;
        }
        Some(Err(e)) => {
            empty_state(ui, t, e);
            return;
        }
        Some(Ok(f)) if f.is_empty() => {
            empty_state(ui, t, "No changes since this checkpoint.");
            return;
        }
        Some(Ok(f)) => f.clone(),
    };
    let (add, del) = files.iter().fold((0u32, 0u32), |(a, d), f| {
        (a + f.additions.unwrap_or(0), d + f.deletions.unwrap_or(0))
    });
    ui.add_space(12.0);
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        label(
            ui,
            text(
                format!(
                    "{} file{} changed since this checkpoint",
                    files.len(),
                    if files.len() == 1 { "" } else { "s" }
                ),
                Type::Body,
                t.c.text_muted,
            ),
        );
        label(
            ui,
            text_font(
                format_churn(add as f64, true),
                mono(12.0, Weight::Regular),
                t.c.diff_added_text,
            ),
        );
        label(
            ui,
            text_font(
                format_churn(del as f64, false),
                mono(12.0, Weight::Regular),
                t.c.diff_removed_text,
            ),
        );
    });
    ui.add_space(8.0);
    ScrollArea::vertical()
        .id_salt(("checkpoint-files", &cp.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            for f in &files {
                let (rect, resp) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
                let r = rect.shrink2(vec2(12.0, 1.0));
                if resp.hovered() {
                    ui.painter()
                        .rect_filled(r, radius(t.radii.sm), t.c.hover_bg);
                }
                let (mark, mc) = status_mark(t, &f.status);
                ui.painter().text(
                    pos2(r.left() + 10.0, r.center().y),
                    egui::Align2::LEFT_CENTER,
                    mark,
                    mono(11.5, Weight::SemiBold),
                    mc,
                );
                let churn = format!(
                    "{}  {}",
                    f.additions
                        .map(|n| format_churn(n as f64, true))
                        .unwrap_or_default(),
                    f.deletions
                        .map(|n| format_churn(n as f64, false))
                        .unwrap_or_default()
                );
                ui.painter().text(
                    pos2(r.right() - 10.0, r.center().y),
                    egui::Align2::RIGHT_CENTER,
                    churn,
                    mono(11.0, Weight::Regular),
                    t.c.text_dim,
                );
                let g = truncated(
                    ui,
                    &f.path,
                    sans(13.0, Weight::Regular),
                    t.c.text_primary,
                    r.width() - 140.0,
                );
                ui.painter().galley(
                    pos2(r.left() + 28.0, r.center().y - g.size().y / 2.0),
                    g,
                    t.c.text_primary,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    s.act(Action::OpenCheckpointDiff {
                        workspace_id: workspace_id.to_string(),
                        checkpoint_id: cp.id.clone(),
                        turn: cp.turn,
                        file: f.clone(),
                    });
                }
            }
        });
}
