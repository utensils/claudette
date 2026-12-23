//! WorkspaceRow keeps the branch and running command list in the same
//! flex column. The glyph and hover actions center on the whole row.
use crate::state::AppState;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, mono},
};
use crate::ui::{
    icons,
    primitives::{radius, truncated},
};
use egui::{Rect, Response, Sense, Ui, Vec2, pos2, vec2};

pub(super) const GLYPH_SLOT: f32 = 14.;
const SUMMARY: f32 = 14.;
const ITEM: f32 = 11. * 1.55;
const ITEM_STEP: f32 = ITEM + 1.;

#[derive(Clone, Copy)]
pub(super) struct Lines {
    pub height: f32,
    pub top: f32,
    summary_top: f32,
}

impl Lines {
    pub fn new(branch: bool, commands: usize, expanded: bool) -> Self {
        let text = if branch { 36. } else { 20. };
        let summary = if commands > 0 { 2. + SUMMARY } else { 0. };
        let content = text
            + summary
            + if expanded {
                commands as f32 * ITEM_STEP
            } else {
                0.
            };
        let height = (content + 8.).max(44.);
        let top = (height - content) / 2.;
        Self {
            height,
            top,
            summary_top: top + text + 2.,
        }
    }

    fn summary(self, info: Rect) -> Rect {
        let left = info.left() + 14f32.min((info.width() - 44.).max(0.));
        Rect::from_min_max(
            pos2(left, info.top() + self.summary_top),
            pos2(info.right(), info.top() + self.summary_top + SUMMARY),
        )
    }
}

fn item_bounds(summary: Rect, index: usize) -> (Rect, Rect) {
    let left = summary.left() + 18f32.min((summary.width() - 40.).max(0.));
    let top = summary.bottom() + 1. + ITEM_STEP * index as f32;
    let item = Rect::from_min_max(pos2(left, top), pos2(summary.right(), top + ITEM));
    (
        item,
        Rect::from_center_size(item.right_center() - vec2(7., 0.), Vec2::splat(14.)),
    )
}

fn label(cmd: &str) -> std::borrow::Cow<'_, str> {
    if cmd.chars().nth(40).is_none() {
        return cmd.into();
    }
    format!("{}...", cmd.chars().take(37).collect::<String>()).into()
}

pub(super) struct List<'a> {
    pub info: Rect,
    pub lines: Lines,
    pub commands: &'a [(u64, String)],
    pub expanded: bool,
}

impl List<'_> {
    /// Leave the branch clickable as part of the workspace. Only the
    /// summary toggles the list and only the matching pane receives Stop.
    pub fn show(
        self,
        ui: &mut Ui,
        s: &mut AppState,
        t: &ThemeTokens,
        row: &Response,
        workspace: &str,
    ) {
        if self.commands.is_empty() {
            return;
        }
        let r = self.lines.summary(self.info);
        let button = ui
            .interact(r, row.id.with("running-summary"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let p = ui
            .painter()
            .with_clip_rect(ui.clip_rect().intersect(self.info));
        let color = if button.hovered() {
            t.c.text_primary
        } else {
            t.c.text_dim
        };
        icons::paint(
            &p,
            Rect::from_center_size(r.left_center() + vec2(6., 0.), Vec2::splat(12.)),
            "terminal",
            t.c.text_muted,
        );
        let text = crate::i18n::tf(
            "sidebar",
            "command_count_running",
            &[("count", &self.commands.len())],
        );
        let g = truncated(
            ui,
            &text,
            mono(11., Weight::Regular),
            color,
            r.width() - 32.,
        );
        let end = r.left() + 16. + g.size().x;
        p.galley(r.left_center() + vec2(16., -g.size().y * 0.5), g, color);
        icons::paint(
            &p,
            Rect::from_center_size(pos2(end + 10., r.center().y), Vec2::splat(12.)),
            if self.expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            t.c.text_dim.gamma_multiply(0.6),
        );
        button.widget_info(|| {
            let name = format!("{}: {text}", crate::i18n::t("sidebar", "command_running"));
            egui::WidgetInfo::selected(egui::Role::Button, true, self.expanded, name)
        });
        if button
            .on_hover_text(crate::i18n::t(
                "sidebar",
                if self.expanded {
                    "command_collapse"
                } else {
                    "command_expand"
                },
            ))
            .clicked()
        {
            super::list::toggle(&mut s.sidebar.commands, workspace);
        }
        if !self.expanded {
            return;
        }
        for (index, (pane, cmd)) in self.commands.iter().enumerate() {
            let (item, stop) = item_bounds(r, index);
            let g = truncated(
                ui,
                &label(cmd),
                mono(11., Weight::Regular),
                t.c.text_dim,
                item.width() - 18.,
            );
            p.galley(
                item.left_center() - vec2(0., g.size().y / 2.),
                g,
                t.c.text_dim,
            );
            let id = row.id.with(("running", pane));
            ui.interact(
                Rect::from_min_max(item.left_top(), pos2(stop.left(), item.bottom())),
                id,
                Sense::hover(),
            )
            .on_hover_text(cmd)
            .widget_info(|| {
                let group = crate::i18n::t("sidebar", "command_running_commands");
                egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{group}: {cmd}"))
            });
            // Always there for the keyboard; painted on hover or focus.
            let action = ui
                .interact(stop, id.with("stop"), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(crate::i18n::t("sidebar", "command_stop"));
            action.widget_info(|| {
                let name = format!("{}: {cmd}", crate::i18n::t("sidebar", "command_stop"));
                egui::WidgetInfo::labeled(egui::Role::Button, true, name)
            });
            if ui.rect_contains_pointer(item) || action.has_focus() {
                if action.hovered() || action.has_focus() {
                    p.rect_filled(stop, radius(2.), t.c.hover_bg);
                }
                icons::paint(
                    &p,
                    stop.shrink(1.),
                    "close",
                    if action.hovered() {
                        t.c.status_stopped
                    } else {
                        t.c.text_dim
                    },
                );
            }
            if action.clicked()
                && let Some(terminal) = s.terminals.panes.get_mut(pane)
                && terminal.workspace_id == workspace
                && terminal.running.as_deref() == Some(cmd)
                && let Err(e) = terminal.interrupt_foreground()
            {
                s.toasts
                    .push(crate::backend::ToastKind::Error, e.to_string());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn branch_and_two_jobs_share_one_row_with_distinct_targets() {
        assert_eq!(Lines::new(false, 0, false).height, 44.);
        assert_eq!(Lines::new(true, 0, false).height, 44.);
        assert_eq!(Lines::new(true, 1, false).height, 60.);
        let lines = Lines::new(true, 2, true);
        assert!((lines.height - 96.1).abs() < 0.01);
        let info = Rect::from_min_size(pos2(56., 148.), vec2(190., lines.height));
        let summary = lines.summary(info);
        assert_eq!(
            summary,
            Rect::from_min_size(pos2(70., 190.), vec2(176., 14.))
        );
        let (first, stop) = item_bounds(summary, 0);
        let (second, stop2) = item_bounds(summary, 1);
        assert_eq!(first.left_top(), pos2(88., 205.));
        assert_eq!(stop.left(), 232.);
        assert!(first.contains_rect(stop) && second.contains_rect(stop2));
        assert!(!first.intersects(second) && !first.intersects(summary));
        assert!((info.bottom() - second.bottom() - 4.).abs() < 0.01);
        let small = lines.summary(Rect::from_min_size(pos2(56., 0.), vec2(55., lines.height)));
        assert!(
            item_bounds(small, 0)
                .0
                .contains_rect(item_bounds(small, 0).1)
        );
    }
    #[test]
    fn command_excerpt_keeps_whole_unicode_characters() {
        assert_eq!(label(&"水".repeat(40)), "水".repeat(40));
        assert_eq!(label(&"水".repeat(41)), format!("{}...", "水".repeat(37)));
    }
}
