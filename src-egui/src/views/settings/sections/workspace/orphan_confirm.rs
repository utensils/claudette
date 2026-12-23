//! The orphan-delete confirmation card (`.storageOrphanConfirmOverlay`): it
//! sticks to the bottom of the pane, lists the paths, and stays up through
//! the delete with its progress, cancel and failure summary.

use std::sync::atomic::Ordering;

use egui::{Rect, Stroke, Ui, pos2, vec2};

use super::{Action, kit};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::views::settings::SettingsAction;

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

fn delete_label(count: usize, deleting: bool) -> String {
    if deleting {
        st("storage_orphaned_deleting").to_string()
    } else if count == 1 {
        st("storage_orphaned_confirm_button").to_string()
    } else {
        tf(
            "settings",
            "storage_orphaned_bulk_confirm_button",
            &[("count", &count)],
        )
    }
}

/// Cancel stops a running delete after the current path; otherwise it
/// dismisses the card.
fn cancel(s: &mut AppState) {
    let g = &mut s.settings_ui.workspace.storage;
    if g.progress.is_none() {
        g.confirm = None;
        g.error = None;
    } else if let Some(c) = &g.cancel {
        c.store(true, Ordering::Relaxed);
        g.cancelling = true;
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t_: &ThemeTokens) {
    let g = &s.settings_ui.workspace.storage;
    let Some(paths) = g.confirm.clone() else {
        return;
    };
    let (progress, cancelling, error) = (g.progress, g.cancelling, g.error.clone());
    ui.add_space(16.0);
    let id = egui::Id::unique("storage-orphan-confirm-height");
    let known: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(0.0);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let y = top.y.min(ui.clip_rect().bottom() - known);
    let room = Rect::from_min_size(pos2(top.x, y), vec2(width, ui.clip_rect().height()));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room));
    let mut dismiss = false;
    let mut delete = false;
    egui::Frame::NONE
        .fill(t_.c.app_bg)
        .stroke(Stroke::new(1.0, t_.c.status_stopped))
        .corner_radius(crate::ui::primitives::radius(6.0))
        .inner_margin(egui::Margin::same(12))
        .show(&mut child, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            let text = if let [path] = paths.as_slice() {
                tf("settings", "storage_orphaned_confirm", &[("path", path)])
            } else {
                tf(
                    "settings",
                    "storage_orphaned_bulk_confirm",
                    &[("count", &paths.len())],
                )
            };
            kit::hint(ui, &text, 12.0, t_.c.text_primary);
            if paths.len() > 1 {
                egui::ScrollArea::vertical()
                    .id_salt("storage-orphan-paths")
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for p in &paths {
                            kit::mono_text(ui, p, 11.0, t_.c.text_dim);
                        }
                    });
            }
            if let Some((done, total)) = progress {
                let text = tf(
                    "settings",
                    "storage_orphaned_bulk_progress",
                    &[("done", &done), ("total", &total)],
                );
                kit::hint(ui, &text, 12.0, t_.c.text_muted);
            }
            if let Some(e) = &error {
                kit::hint(ui, e, 11.0, t_.c.status_stopped);
            }
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.allocate_ui_with_layout(vec2(ui.available_width(), 34.0), layout, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let label = delete_label(paths.len(), progress.is_some());
                let red = Some(t_.c.status_stopped);
                delete = kit::icon_btn(ui, t_, &label, Some("delete"), progress.is_none(), red)
                    .clicked();
                let label = if cancelling {
                    st("storage_orphaned_cancelling")
                } else {
                    t("common", "cancel")
                };
                dismiss = kit::icon_btn(ui, t_, label, None, !cancelling, None).clicked();
            });
        });
    let height = child.min_rect().height();
    if (height - known).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(id, height));
        ui.ctx().request_repaint();
    }
    ui.allocate_space(vec2(width, height));
    if dismiss {
        cancel(s);
    }
    if delete {
        s.act(crate::state::Action::Settings(SettingsAction::Workspace(
            Action::PurgeOrphans(paths),
        )));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_button_is_busy_while_deleting() {
        assert_eq!(delete_label(1, false), "Delete from disk");
        assert_eq!(delete_label(2, false), "Delete 2 from disk");
        assert_eq!(delete_label(2, true), st("storage_orphaned_deleting"));
    }

    #[test]
    fn cancel_dismisses_when_idle_and_only_signals_a_running_delete() {
        let mut s = AppState::default();
        let g = &mut s.settings_ui.workspace.storage;
        g.confirm = Some(vec!["/a".into()]);
        g.error = Some("x".into());
        cancel(&mut s);
        let g = &mut s.settings_ui.workspace.storage;
        assert!(g.confirm.is_none() && g.error.is_none());
        g.confirm = Some(vec!["/a".into()]);
        g.progress = Some((0, 1));
        g.cancel = Some(Default::default());
        cancel(&mut s);
        let g = &s.settings_ui.workspace.storage;
        assert!(g.confirm.is_some() && g.cancelling);
        assert!(g.cancel.as_ref().unwrap().load(Ordering::Relaxed));
    }
}
