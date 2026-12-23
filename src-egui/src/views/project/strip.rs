//! The cards of the project's active workspaces.

use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::format::{format_churn, format_elapsed_compact, snippet};
use crate::i18n::{t as tr, tf};
use crate::project::page::{needs_you_count, strip_entries};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{paint_focus_ring, radius, truncated};
use crate::views::dashboard::model::{self, Entry};
use crate::views::dashboard::strip_markdown;

const GAP: f32 = 12.0;
const HEIGHT: f32 = 82.0;

fn state_color(t: &ThemeTokens, state: AgentState) -> Color32 {
    match state {
        AgentState::Running => t.c.accent_text,
        AgentState::NeedsYou => t.c.badge_ask,
        AgentState::Plan => t.c.badge_plan,
        AgentState::Done => t.c.badge_done,
        AgentState::Stopped => t.c.status_stopped,
        AgentState::Idle => t.c.text_muted,
        AgentState::Sleeping => t.c.text_dim,
    }
}

/// A text link with an underline, as the page's "Show all" controls.
pub(super) fn text_link(ui: &mut Ui, t: &ThemeTokens, label: &str) -> egui::Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_owned(), Type::Caption.font(), t.c.text_primary);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    ui.painter().galley(rect.min, galley, t.c.text_primary);
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.text_primary),
    );
    if response.has_focus() {
        paint_focus_ring(ui.painter(), rect.expand(2.0), 3.0, t);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, entries: &[Entry]) {
    let need = needs_you_count(entries);
    let (running, _) = model::live_counts(entries);
    let mut summary = Vec::new();
    if need > 0 {
        summary.push(tf("common", "project_strip_needs_you", &[("count", &need)]));
    }
    if running > 0 {
        summary.push(tf(
            "common",
            "project_strip_running",
            &[("count", &running)],
        ));
    }
    let expanded = s.project_page.strip_expanded;
    let has_more = entries.len() > strip_entries(entries, false).len();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(10.0, 4.0);
        ui.label(
            egui::RichText::new(tr("common", "project_strip_title"))
                .font(Type::Title.font())
                .color(t.c.text_primary),
        );
        if !summary.is_empty() {
            ui.label(
                egui::RichText::new(summary.join(", "))
                    .font(Type::Caption.font())
                    .color(t.c.text_muted),
            );
        }
        if has_more {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let label = if expanded {
                    tr("common", "project_strip_show_fewer").to_owned()
                } else {
                    tf(
                        "common",
                        "project_strip_show_all",
                        &[("count", &entries.len())],
                    )
                };
                if text_link(ui, t, &label).clicked() {
                    s.project_page.strip_expanded = !expanded;
                }
            });
        }
    });
    ui.add_space(10.0);
    let shown = strip_entries(entries, s.project_page.strip_expanded);
    let width = ui.available_width();
    let per_row = (((width + GAP) / (220.0 + GAP)).floor() as usize).max(1);
    for (i, row) in shown.chunks(per_row).enumerate() {
        if i > 0 {
            ui.add_space(GAP);
        }
        let card = (width - GAP * (row.len() - 1) as f32) / row.len() as f32;
        let (line, _) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::hover());
        for (j, entry) in row.iter().enumerate() {
            let min = line.min + vec2(j as f32 * (card + GAP), 0.0);
            let rect = Rect::from_min_size(min, vec2(card, HEIGHT));
            card_ui(ui, s, t, rect, entry);
        }
    }
}

fn card_ui(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, rect: Rect, e: &Entry) {
    let response = ui.interact(rect, ui.scope_id().with(("strip", &e.id)), Sense::click());
    let label = format!("{}, {}", e.name, e.status.label());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    if response.clicked() {
        s.act(Action::SelectWorkspace(e.id.clone()));
    }
    if response.has_focus() {
        response.scroll_to_me(None);
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let fill = if response.hovered() {
        t.c.surface_raised.lerp_to_gamma(t.c.text_primary, 0.04)
    } else {
        t.c.surface_raised
    };
    let r = radius(t.radii.lg);
    ui.painter().rect(
        rect,
        r,
        fill,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    if response.has_focus() {
        paint_focus_ring(ui.painter(), rect, t.radii.lg, t);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand);
    let inner = rect.shrink2(vec2(14.0, 12.0));
    let header = inner.top() + 10.0;
    let glyph = Rect::from_center_size(
        pos2(inner.left() + 6.0, header),
        Vec2::splat(GlyphSize::X1.side()),
    );
    agent_status::paint(ui, glyph, t, e.status, GlyphSize::X1, true);
    let state = ui.painter().layout_no_wrap(
        e.status.label().to_owned(),
        Type::Caption.font(),
        state_color(t, e.status),
    );
    let state_x = inner.right() - state.size().x;
    ui.painter().galley(
        pos2(state_x, header - state.size().y / 2.0),
        state,
        t.c.text_muted,
    );
    let name_x = glyph.right() + 10.0;
    let name = truncated(
        ui,
        &e.name,
        Type::BodyStrong.font(),
        t.c.text_primary,
        state_x - name_x - 10.0,
    );
    ui.painter().galley(
        pos2(name_x, header - name.size().y / 2.0),
        name,
        t.c.text_primary,
    );
    // The pending question or plan line, ahead of the last message.
    let activity = crate::views::dashboard::attention::workspace_summary(s, &e.id)
        .or_else(|| {
            s.last_messages
                .get(&e.id)
                .map(|m| snippet(&strip_markdown(&m.content), 160))
        })
        .filter(|a| !a.is_empty())
        .unwrap_or_else(|| tr("common", "dashboard_no_messages").to_owned());
    let activity = truncated(
        ui,
        &activity,
        Type::Body.font(),
        t.c.text_muted,
        inner.width(),
    );
    ui.painter().galley(
        pos2(inner.left(), inner.top() + 24.0),
        activity,
        t.c.text_muted,
    );
    let meta = mono(Type::Meta.size(), Weight::Regular);
    let mut x = inner.left();
    let y = inner.bottom() - 8.0;
    let put = |ui: &Ui, x: &mut f32, text: String, color: Color32, gap: f32| {
        let painted = ui.painter().text(
            pos2(*x, y),
            egui::Align2::LEFT_CENTER,
            text,
            meta.clone(),
            color,
        );
        *x = painted.right() + gap;
    };
    if let Some(m) = s.dashboard.analytics.totals.get(&e.id)
        && (m.additions > 0 || m.deletions > 0)
    {
        put(
            ui,
            &mut x,
            format_churn(m.additions as f64, true),
            t.c.diff_added_text,
            6.0,
        );
        put(
            ui,
            &mut x,
            format_churn(m.deletions as f64, false),
            t.c.diff_removed_text,
            10.0,
        );
    }
    if let Some(pr) = s.pr.get(&e.id)
        && let Some(number) = pr.number
    {
        if let Some(tag) = crate::views::workspace_meta::pr_tag(pr) {
            let icon = Rect::from_min_size(pos2(x, y - 6.0), Vec2::splat(12.0));
            icons::paint(ui.painter(), icon, tag.glyph, t.c.text_dim);
            x += 16.0;
        }
        put(ui, &mut x, format!("#{number}"), t.c.text_dim, 10.0);
    }
    if e.status == AgentState::Running
        && let Some(started) = s
            .live
            .values()
            .filter(|l| l.workspace_id == e.id)
            .map(|l| l.started)
            .min()
    {
        put(
            ui,
            &mut x,
            format_elapsed_compact(started.elapsed().as_secs()),
            t.c.text_dim,
            10.0,
        );
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
    }
}
