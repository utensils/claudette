//! The standalone ⌘K picker, distinct from the
//! command palette's Switch Workspace submenu. Preserve workspace order.
use claudette::model::Workspace;
use egui::{
    Align2, Context, Frame, Id, Rect, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2, pos2, vec2,
};

use super::{Effect, LH, hline, take_keys};
use crate::i18n::t;
use crate::state::{Action, AppState, PaletteState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};
use crate::ui::primitives::{radius, truncated};

const ROW: f32 = 8. + 14. * LH + 2. + 12. * LH + 8.;
const INPUT: f32 = 42.;

fn matches<'a>(s: &'a AppState, query: &str) -> Vec<&'a Workspace> {
    let q = query.to_lowercase();
    // The picker lists every workspace, archived ones included.
    s.workspaces
        .iter()
        .filter(|ws| {
            q.is_empty()
                || ws.name.to_lowercase().contains(&q)
                || ws.branch_name.to_lowercase().contains(&q)
        })
        .collect()
}

pub(super) fn show(
    ctx: &Context,
    theme: &ThemeTokens,
    state: &mut PaletteState,
    s: &AppState,
) -> (Option<Effect>, bool) {
    let keys = take_keys(ctx, false);
    if keys.esc {
        return (None, true);
    }
    let screen = ctx.content_rect();
    let width = 520.0_f32.min(screen.width() - 16.) - 2.;
    let height = 400.0_f32.min(screen.height() - 48.) - 2.;
    let mut chosen = None;
    let id = Id::unique("workspace-finder");
    let modal = crate::ui::modal::new(id)
        .backdrop_color(theme.c.overlay_bg)
        .frame(
            Frame::NONE
                .fill(theme.c.app_bg)
                .stroke(Stroke::new(1., theme.c.sidebar_border))
                .corner_radius(radius(theme.radii.xl))
                .shadow(theme.shadow_lg.to_egui()),
        )
        .area(crate::ui::modal::area(id.with("area")).anchor(Align2::CENTER_TOP, vec2(0., 40.)))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_height(height);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (header, _) = ui.allocate_exact_size(vec2(width, INPUT), Sense::hover());
            let input = header.shrink2(vec2(16., 12.));
            let font = sans(14., Weight::Regular);
            let response = ui.put(
                input,
                TextEdit::singleline(&mut state.query)
                    .id(id.with("search"))
                    .frame(Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .desired_width(input.width())
                    .font(font.clone())
                    .text_color(theme.c.text_primary)
                    .hint_text(
                        egui::RichText::new(t("common", "fuzzy_placeholder"))
                            .font(font)
                            .color(theme.c.text_dim),
                    ),
            );
            if !response.has_focus() {
                response.request_focus();
            }
            ui.advance_cursor_after_rect(header);
            hline(ui, theme.c.divider);
            let reset = std::mem::take(&mut state.just_opened) || response.changed();
            if reset {
                state.selected = 0;
            }
            let entries = matches(s, &state.query);
            if entries.is_empty() {
                ui.add_space(20.);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(t("common", "fuzzy_empty"))
                            .font(sans(13., Weight::Regular))
                            .color(theme.c.text_dim),
                    )
                });
                return;
            }
            state.selected = (state.selected + keys.down)
                .saturating_sub(keys.up)
                .min(entries.len() - 1);
            if keys.enter {
                chosen = Some(entries[state.selected].id.clone());
            }
            Frame::NONE.inner_margin(4).show(ui, |ui| {
                let mut scroll = ScrollArea::vertical()
                    .id_salt(id.with("rows"))
                    .auto_shrink([false, false]);
                if reset {
                    scroll = scroll.vertical_scroll_offset(0.);
                }
                scroll.show_rows(ui, ROW, entries.len(), |ui, range| {
                    if keys.down + keys.up > 0 {
                        let y = (state.selected as f32 - range.start as f32) * ROW;
                        let target = Rect::from_min_size(
                            ui.next_widget_position() + vec2(0., y),
                            vec2(1., ROW),
                        );
                        ui.scroll_to_rect(target, None);
                    }
                    for i in range {
                        let ws = entries[i];
                        let (r, response) =
                            ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
                        let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
                        if response.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
                            state.selected = i;
                        }
                        paint_row(ui, theme, s, ws, r, state.selected == i);
                        if response.clicked() {
                            chosen = Some(ws.id.clone());
                        }
                    }
                });
            });
        });
    if modal.should_close() {
        return (None, true);
    }
    let close = chosen.is_some();
    (
        chosen.map(|id| Effect::Run(Action::SelectWorkspace(id))),
        close,
    )
}

fn paint_row(ui: &Ui, theme: &ThemeTokens, s: &AppState, ws: &Workspace, r: Rect, selected: bool) {
    let p = ui.painter();
    if selected {
        p.rect_filled(r, radius(theme.radii.md), theme.c.selected_bg);
    }
    let repo = s.repo(&ws.repository_id).map_or("", |r| r.name.as_str());
    let meta = format!("{} · {}", repo, ws.branch_name);
    let name = truncated(
        ui,
        &ws.name,
        sans(14., Weight::Medium),
        theme.c.text_primary,
        r.width() - 24.,
    );
    let details = truncated(
        ui,
        &meta,
        mono(12., Weight::Regular),
        theme.c.text_dim,
        r.width() - 24.,
    );
    let y = r.top() + 8. + 14. * LH * 0.5;
    p.galley(
        pos2(r.left() + 12., y - name.size().y * 0.5),
        name,
        theme.c.text_primary,
    );
    let y = r.bottom() - 8. - 12. * LH * 0.5;
    p.galley(
        pos2(r.left() + 12., y - details.size().y * 0.5),
        details,
        theme.c.text_dim,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;

    #[test]
    fn matches_name_and_branch_in_order_including_archives() {
        let mut s = AppState::default();
        let mut a = workspace("1");
        a.name = "orchid".into();
        a.branch_name = "fix/PRoject-Settings".into();
        let mut b = workspace("2");
        b.name = "Project B".into();
        let mut c = workspace("3");
        c.name = "Archived project".into();
        c.status = claudette::model::WorkspaceStatus::Archived;
        s.workspaces = vec![a, b, c];
        assert_eq!(matches(&s, "").len(), 3);
        assert_eq!(
            matches(&s, "JECT")
                .iter()
                .map(|ws| ws.id.as_str())
                .collect::<Vec<_>>(),
            ["1", "2", "3"]
        );
        assert!(matches(&s, "nothing here").is_empty());
    }
}
