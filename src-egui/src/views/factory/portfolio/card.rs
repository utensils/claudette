//! Shared portfolio card. The dashboard has no repository filter or history section.
use super::*;
use crate::ui::primitives::{Level, divider, paint_focus_ring, surface, truncated};
use crate::views::dashboard::text_width;
use egui::{Frame, Margin};

pub fn dashboard(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    if !s.factory.has_live_factories() {
        return;
    }
    if let Some(c) = s.factory.want_portfolio(None, PORTFOLIO_REFRESH) {
        s.send(c);
    }
    ui.ctx().request_repaint_after(PORTFOLIO_REFRESH);
    let data = s.factory.dashboard.data.clone();
    let err = s.factory.dashboard.error.clone();
    // 12px above and 16px on either side.
    // Return the side gutters to the controls at very narrow widths.
    let side = if ui.available_width() < 340. { 0 } else { 16 };
    Frame::NONE
        .inner_margin(Margin {
            left: side,
            right: side,
            top: 12,
            bottom: 24,
        })
        .show(ui, |ui| {
            show(ui, s, t, data.as_deref(), err.as_deref());
        });
}

fn summary(rows: &[FactoryOverviewRow]) -> String {
    let (active, paused, drafts) = counts(rows);
    let mut parts = vec![tf(NS, "count_active", &[("count", &active)])];
    if paused > 0 {
        parts.push(tf(NS, "count_paused", &[("count", &paused)]));
    }
    if drafts > 0 {
        parts.push(tf(NS, "count_not_started", &[("count", &drafts)]));
    }
    parts.push(tf(
        NS,
        "spend_today",
        &[("amount", &today(rows.iter().map(|r| &r.today)))],
    ));
    parts.join(" · ")
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    p: Option<&Portfolio>,
    error: Option<&str>,
) {
    let repo = p.and_then(|p| p.repo_id.as_deref());
    let id = Id::unique(("portfolio-filter", repo));
    let mut needs = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    surface(ui, t, Level::Raised, 0., |ui| {
        // The width includes the card's 1px border.
        ui.set_width(ui.available_width() - 2.0);
        ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
        let count = p.filter(|p| !p.rows.is_empty()).map(|p| summary(&p.rows));
        if header(ui, t, count.as_deref(), &mut needs) {
            act(s, FactoryAction::ShowSetup(repo.map(str::to_owned)));
        }
        divider(ui, t.c.border_subtle);
        if let Some(e) = error {
            row(ui, t, true, |ui| {
                para(
                    ui,
                    tf(NS, "load_error", &[("message", &e)]),
                    Type::Body,
                    t.c.status_stopped,
                )
            });
        }
        let Some(p) = p else {
            if error.is_none() {
                panel_empty(ui, t, crate::i18n::t("factory", "loading"));
            }
            return;
        };
        if p.rows.is_empty() {
            panel_empty(ui, t, tr(NS, "empty"));
            return;
        }
        table(ui, s, t, p, needs);
        inbox(ui, s, t, &p.rows);
    });
    ui.data_mut(|d| d.insert_temp(id, needs));
}

fn header(ui: &mut Ui, t: &ThemeTokens, count: Option<&str>, needs: &mut bool) -> bool {
    let title = tr(NS, "title");
    let new = tr(NS, "new_factory");
    let filter = tr(NS, "filter_needs_you");
    let font = sans(Type::Caption.size(), Weight::Medium);
    let new_w = text_width(ui, new, font.clone()) + 16.;
    let filter_w = text_width(ui, filter, font) + 18.;
    let action_w = new_w + if count.is_some() { filter_w + 8. } else { 0. };
    let title_w = text_width(ui, title, Type::BodyStrong.font());
    let meta_font = mono(Type::Meta.size(), Weight::Regular);
    let full =
        title_w + count.map_or(0., |c| text_width(ui, c, meta_font.clone()) + 8.) + action_w + 12.;
    let mut clicked = false;
    Frame::NONE
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            let w = ui.available_width();
            let mut actions = |ui: &mut Ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                if count.is_some() && toggle(ui, t, filter, filter_w.min(w), *needs) {
                    *needs = !*needs;
                }
                clicked = Button::new(new).small().max_width(w).show(ui, t).clicked();
            };
            if full <= w {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.;
                    label(ui, text(title, Type::BodyStrong, t.c.text_primary));
                    if let Some(c) = count {
                        label(ui, text_font(c, meta_font, t.c.text_muted));
                    }
                    ui.add_space((ui.available_width() - action_w).max(0.));
                    actions(ui);
                });
            } else {
                para(ui, title, Type::BodyStrong, t.c.text_primary);
                if let Some(c) = count {
                    ui.add_space(4.);
                    ui.add(egui::Label::new(text_font(c, meta_font, t.c.text_muted)).wrap());
                }
                ui.add_space(8.);
                ui.horizontal_wrapped(actions);
            }
        });
    clicked
}

fn toggle(ui: &mut Ui, t: &ThemeTokens, name: &str, width: f32, on: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(width, 24.), Sense::click());
    let bg = if on {
        t.c.selected_bg
    } else if resp.hovered() {
        t.c.hover_bg
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect(
        rect,
        8.,
        bg,
        Stroke::new(
            1.,
            if on {
                t.c.text_muted
            } else {
                t.c.border_subtle
            },
        ),
        egui::StrokeKind::Inside,
    );
    let fg = if on { t.c.text_primary } else { t.c.text_muted };
    let g = truncated(
        ui,
        name,
        sans(Type::Caption.size(), Weight::Medium),
        fg,
        (width - 12.).max(1.),
    );
    ui.painter().galley(rect.center() - g.size() / 2., g, fg);
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, 8., t);
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, name));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn inbox(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, rows: &[FactoryOverviewRow]) {
    let waiting = waiting(rows);
    let line = inbox_text(&waiting);
    row(ui, t, false, |ui| {
        let Some(top) = waiting.first() else {
            para(ui, line, Type::Body, t.c.text_muted);
            return;
        };
        let review = tr(NS, "review_them");
        let button_width = text_width(ui, review, sans(Type::Caption.size(), Weight::Medium)) + 16.;
        let w = ui.available_width();
        let stack = w < button_width + 180.;
        let open = |ui: &mut Ui| {
            Button::new(review)
                .small()
                .max_width(w)
                .show(ui, t)
                .clicked()
        };
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.;
            glyph(ui, t, AgentState::NeedsYou, false);
            let text_w = ui.available_width() - if stack { 0. } else { button_width + 12. };
            ui.allocate_ui_with_layout(vec2(text_w, 20.), Layout::top_down(Align::Min), |ui| {
                ui.set_width(text_w);
                para(ui, line, Type::Body, t.c.text_muted);
            });
            if !stack {
                clicked = open(ui);
            }
        });
        if stack {
            ui.add_space(8.);
            clicked = open(ui);
        }
        if clicked {
            open_overview(s, top);
        }
    });
}
