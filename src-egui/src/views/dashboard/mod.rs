//! Dashboard (no workspace selected): PanelHeader with the right-sidebar toggle,
//! then the body: header (mascot, live line, range, New workspace), the
//! six StatTiles, the plan-usage strip, and active workspaces.

pub(super) mod analytics;
pub(super) mod attention;
mod card_footer;
pub mod model;
pub(super) mod stats;
mod usage_strip;
pub(crate) mod welcome;
pub(super) mod workspaces;

use claudette::metrics::MetricsRange;
use egui::{Color32, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2};

use crate::backend::Command;
use crate::format::snippet;
use crate::i18n;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;
use crate::ui::mascot::{self, MascotSize, Pose};
use crate::ui::panel_header::panel_header;
use crate::ui::primitives::{Button, lerp_color, paint_edge_highlight, paint_focus_ring, radius};

use super::Cx;
use model::Entry;

/// Plain text from Markdown, for card previews.
pub fn strip_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_fence = false;
    for line in s.lines() {
        let tl = line.trim_start();
        if tl.starts_with("```") {
            if !in_fence {
                out.push_str("[code] ");
            }
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            continue;
        }
        let l = tl.trim_start_matches('#').trim_start();
        let l = l
            .strip_prefix("- ")
            .or_else(|| l.strip_prefix("* "))
            .or_else(|| l.strip_prefix("+ "))
            .unwrap_or(l);
        out.push_str(l);
        out.push(' ');
    }
    let out = out.replace("**", "").replace('`', "").replace("__", "");
    snippet(&out, 240)
}

/// Working while any agent runs, done when work waits for review, idle
/// otherwise.
pub fn mascot_pose(entries: &[Entry]) -> Pose {
    let c = model::filter_counts(entries, "");
    if c[&model::StatusFilter::Running] > 0 {
        Pose::Working
    } else if c[&model::StatusFilter::Review] > 0 {
        Pose::Done
    } else {
        Pose::Idle
    }
}

/// `color-mix(in srgb, <c> <pct>, transparent)`.
pub(crate) fn mix_transparent(c: Color32, pct: f32) -> Color32 {
    c.gamma_multiply(pct)
}

/// Active workspaces as dashboard entries, in sidebar order (unsorted).
pub(super) fn entries(s: &AppState) -> Vec<Entry> {
    s.active_workspaces()
        .chain(s.remotes.active_workspaces())
        .map(|w| Entry {
            id: w.id.clone(),
            name: w.name.clone(),
            branch: w.branch_name.clone(),
            repo_id: w.repository_id.clone(),
            repo_name: s
                .repo(&w.repository_id)
                .map(|r| r.name.clone())
                .unwrap_or_default(),
            status: s.workspace_state(w),
            last_used: s
                .last_messages
                .get(&w.id)
                .map(|m| m.created_at.clone())
                .unwrap_or_else(|| w.created_at.clone()),
        })
        .collect()
}

/// Dashboard and PortfolioPage share the same title bar and sidebar toggle.
pub(crate) fn page_header(ui: &mut Ui, s: &mut AppState, cx: &Cx, id: &str) {
    let t = cx.t;
    let right_open = s.right_open;
    let toggle_title = right_toggle_title(s);
    panel_header(
        ui,
        t,
        cx.chrome,
        id,
        |_| {},
        |ui| {
            let resp = panel_toggle(ui, t, "rail", &toggle_title, right_open);
            let action = "global.toggle-right-sidebar";
            crate::views::workspace_meta::toggle_badge(ui, s, t, resp.rect, action);
            if resp.clicked() {
                s.act(Action::ToggleRight);
            }
        },
    );
}

fn right_toggle_title(s: &AppState) -> String {
    crate::views::workspace_meta::title_with_keys(
        s,
        i18n::t("common", "panel_toggle_changes"),
        "global.toggle-right-sidebar",
    )
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    // Opening the dashboard reads plan usage, honouring the 5-minute caches.
    // Only a frame that follows a frame without the dashboard counts as opening
    // (a second pass within one frame does not).
    let frame = ui.ctx().cumulative_frame_nr();
    let mounted = s.usage.last_frame.is_none_or(|f| frame > f + 1);
    if mounted {
        s.send(Command::LoadUsage { force: false });
    }
    s.usage.last_frame = Some(frame);

    if let Some(repo) = s
        .sidebar
        .project
        .as_deref()
        .and_then(|id| s.repo(id))
        .cloned()
    {
        super::project::show(ui, s, cx, &repo, mounted);
        return;
    }
    page_header(ui, s, cx, "dashboard");
    let entries = entries(s);
    ScrollArea::vertical()
        .id_salt("dashboard-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let inset = if ui.available_width() < 390. { 16 } else { 32 };
            egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: inset,
                    right: inset,
                    top: 24,
                    bottom: 40,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    header(ui, s, cx, &entries);
                    ui.add_space(24.0);
                    if let Some(kind) = stats::show(ui, s, t) {
                        s.act(Action::OpenMetric(kind));
                    }
                    ui.add_space(24.0);
                    crate::views::factory::portfolio::dashboard(ui, s, t);
                    attention::show(ui, s, t);
                    usage_strip::show(ui, s, t);
                    ui.add_space(24.0);
                    analytics::refresh(ui, s, &entries, mounted);
                    if entries.is_empty() && s.hydrated {
                        welcome::empty(ui, s, cx.t);
                    } else {
                        workspaces::show(ui, s, cx, entries);
                    }
                    ui.add_space(24.0);
                    analytics::show(ui, s, t);
                    workspaces::archived(ui, s, cx);
                });
        });
}

/// Run `add` in a child Ui confined to `rect`.
pub(crate) fn place<R>(
    ui: &mut Ui,
    rect: Rect,
    layout: egui::Layout,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect).layout(layout));
    child.spacing_mut().item_spacing = Vec2::ZERO;
    add(&mut child)
}

/// Y of the first row's baseline inside a galley (to align mixed fonts).
pub(crate) fn baseline(g: &egui::Galley) -> f32 {
    g.rows
        .first()
        .map(|r| r.pos.y + r.row.glyphs.first().map_or(r.row.size.y, |gl| gl.pos.y))
        .unwrap_or(0.0)
}

pub(crate) fn text_width(ui: &Ui, s: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(s.to_string(), font, Color32::WHITE)
        .size()
        .x
}

fn header(ui: &mut Ui, s: &mut AppState, cx: &Cx, entries: &[Entry]) {
    let t = cx.t;
    let (running, need_you) = model::live_counts(entries);
    let w = ui.available_width();
    let text_offset = MascotSize::S48.width() + 12.;
    let text_w = (w - text_offset).max(1.);
    let title = ui.painter().layout(
        i18n::t("common", "dashboard_title").into(),
        Type::TitleLg.font(),
        t.c.text_primary,
        text_w,
    );
    let live = ui.painter().layout(
        model::live_line(running, need_you),
        Type::Body.font(),
        t.c.text_muted,
        text_w,
    );
    let lead_w = text_offset + title.size().x.max(live.size().x);
    let title_h = title.size().y.max(28.);
    let live_h = live.size().y.max(20.);
    let lead_h = title_h + live_h;
    let opts = range_options();
    let seg_w = segmented_sm_width(ui, &opts);
    // The welcome card already has a primary action.
    let show_button = !s.repos.is_empty() && !entries.is_empty();
    let new_workspace = i18n::t("dashboard", "new_workspace");
    let actions_w = if show_button {
        seg_w + 8. + 26. + 14. + 4. + text_width(ui, new_workspace, Type::BodyStrong.font())
    } else {
        seg_w
    };

    // Two nested wrapping rows: a narrow center pane can fit the range and the
    // action only on separate lines.
    let one_row = lead_w + 16. + actions_w <= w;
    let split = show_button && actions_w > w;
    let actions_h = if split {
        28. + 8. + 32.
    } else if show_button {
        32.
    } else {
        28.
    };
    let h = if one_row {
        lead_h
    } else {
        lead_h + 16. + actions_h
    };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let lead = Rect::from_min_size(rect.min, vec2(lead_w.min(w), lead_h));
    let row = egui::Layout::left_to_right(egui::Align::Center);
    place(ui, lead, row, |ui| {
        mascot::mascot(ui, mascot_pose(entries), MascotSize::S48, t);
        let x = lead.left() + text_offset;
        ui.painter().galley(
            pos2(x, lead.top() + (title_h - title.size().y) / 2.),
            title,
            t.c.text_primary,
        );
        ui.painter().galley(
            pos2(x, lead.bottom() - (live_h + live.size().y) / 2.),
            live,
            t.c.text_muted,
        );
    });

    let start = if one_row {
        pos2(rect.right() - actions_w, rect.center().y - actions_h / 2.)
    } else {
        pos2(rect.left(), lead.bottom() + 16.)
    };
    let range_rect = Rect::from_min_size(start, vec2(seg_w, if split { 28. } else { actions_h }));
    place(ui, range_rect, row, |ui| {
        let mut range = s.metrics_range;
        if segmented_sm(ui, t, &mut range, &opts).changed() {
            s.metrics_range = range;
            s.metrics_pending = true;
            s.send(Command::RefreshMetrics { range: Some(range) });
        }
    });
    if show_button {
        let pos = if split {
            range_rect.left_bottom() + vec2(0., 8.)
        } else {
            range_rect.right_top() + vec2(8., 0.)
        };
        let action = Rect::from_min_size(pos, vec2((rect.right() - pos.x).max(1.), 32.));
        place(ui, action, row, |ui| {
            if Button::primary(new_workspace)
                .icon("add")
                .max_width(action.width())
                .enabled(s.new_workspace.is_none())
                .show(ui, t)
                .on_hover_text(
                    "Use the most recent project. Shift-click to choose a project and name.",
                )
                .clicked()
            {
                let repo = if ui.input(|i| i.modifiers.shift) {
                    None
                } else {
                    welcome::recent_projects(s).into_iter().next().map(|r| r.id)
                };
                s.act(Action::ShowNewWorkspace(repo));
            }
        });
    }
}

fn range_options() -> [(MetricsRange, &'static str); 3] {
    [
        MetricsRange::Today,
        MetricsRange::SevenDays,
        MetricsRange::ThirtyDays,
    ]
    .map(|range| (range, range_label(range)))
}

pub(crate) fn range_label(r: MetricsRange) -> &'static str {
    i18n::t(
        "dashboard",
        match r {
            MetricsRange::Today => "range_today",
            MetricsRange::SevenDays => "range_7d",
            MetricsRange::ThirtyDays => "range_30d",
        },
    )
}

// ------------------------------------------------ SegmentedControl size sm

fn segmented_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Medium)
}

/// Width of a `size="sm"` SegmentedControl: options are 22px tall with
/// 8px side padding, 2px apart, inside a 2px pad and 1px border.
pub(crate) fn segmented_sm_width<T>(ui: &Ui, options: &[(T, &str)]) -> f32 {
    let inner: f32 = options
        .iter()
        .map(|(_, l)| text_width(ui, l, segmented_font()) + 16.0)
        .sum();
    inner + 2.0 * options.len().saturating_sub(1) as f32 + 6.0
}

/// `SegmentedControl size="sm"`; the selected option is a raised surface.
pub(crate) fn segmented_sm<T: PartialEq + Copy>(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut T,
    options: &[(T, &str)],
) -> egui::Response {
    let total = segmented_sm_width(ui, options);
    let (rect, mut resp) = ui.allocate_exact_size(vec2(total, 28.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        radius(t.radii.md),
        t.c.sidebar_bg,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 3.0;
    for (i, (opt, label)) in options.iter().enumerate() {
        let galley =
            painter.layout_no_wrap(label.to_string(), segmented_font(), Color32::PLACEHOLDER);
        let r = Rect::from_min_size(
            pos2(x, rect.top() + 3.0),
            vec2(galley.size().x + 16.0, 22.0),
        );
        let id = resp.id.with(i);
        let chosen = *value == *opt || (i == 0 && options.iter().all(|(o, _)| o != value));
        let seg = ui.interact(r, id, crate::ui::roving::sense(ui, id, chosen));
        let selected = *value == *opt;
        seg.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, *label));
        let (bg, fg) = if selected {
            (t.c.surface_raised, t.c.text_primary)
        } else if seg.hovered() {
            (t.c.hover_bg, t.c.text_primary)
        } else {
            (Color32::TRANSPARENT, t.c.text_muted)
        };
        if selected {
            painter.add(t.shadow_sm.to_egui().as_shape(r, radius(t.radii.sm)));
        }
        painter.rect_filled(r, radius(t.radii.sm), bg);
        if selected {
            paint_edge_highlight(&painter, r, t.radii.sm, t.c.edge_highlight);
        }
        painter.galley(
            pos2(
                r.center().x - galley.size().x / 2.0,
                r.center().y - galley.size().y / 2.0,
            ),
            galley,
            fg,
        );
        if seg.has_focus() {
            paint_focus_ring(&painter, r, t.radii.sm, t);
        }
        let seg = seg.on_hover_cursor(egui::CursorIcon::PointingHand);
        if seg.clicked() && !selected {
            *value = *opt;
            resp.mark_changed();
        }
        x = r.right() + 2.0;
    }
    let ids: Vec<_> = (0..options.len()).map(|i| resp.id.with(i)).collect();
    if let Some(next) = crate::ui::roving::arrows(ui, &ids)
        && *value != options[next].0
    {
        *value = options[next].0;
        resp.mark_changed();
    }
    resp
}

// ------------------------------------------------------ PanelToggleButton

/// A panel toggle button: 4px padding, radius 6, muted at rest; on =
/// primary glyph on a 10% primary wash with the glyph's rect filled at 20%.
fn panel_toggle(ui: &mut Ui, t: &ThemeTokens, glyph: &str, tip: &str, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    if ui.is_rect_visible(rect) {
        let hovered = resp.hovered();
        let primary = t.c.text_primary;
        let (bg, fg) = match (on, hovered) {
            (true, false) => (mix_transparent(primary, 0.10), primary),
            (true, true) => (mix_transparent(primary, 0.14), primary),
            (false, true) => (t.c.hover_bg, primary),
            (false, false) => (Color32::TRANSPARENT, t.c.text_muted),
        };
        let p = ui.painter();
        p.rect_filled(rect, radius(6.0), bg);
        let ir = Rect::from_center_size(rect.center(), Vec2::splat(16.0));
        if on {
            // The active glyph's rect is filled.
            let s = ir.width() / 16.0;
            let r = Rect::from_min_max(ir.min + vec2(2.0, 2.5) * s, ir.min + vec2(14.0, 13.5) * s);
            p.rect_filled(r, 0.0, lerp_color(Color32::TRANSPARENT, fg, 0.2));
        }
        icons::paint(p, ir, glyph, fg);
        if resp.has_focus() {
            paint_focus_ring(p, rect, 6.0, t);
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_markdown_for_snippets() {
        assert_eq!(
            strip_markdown("# Done\n\n- **fixed** the `bug`\n```rs\nx\n```\nok"),
            "Done fixed the bug [code] ok"
        );
    }

    #[test]
    fn range_labels_match_their_copy() {
        assert_eq!(range_label(MetricsRange::ThirtyDays), "30 days");
        assert_eq!(range_label(MetricsRange::Today), "Today");
    }
}

#[cfg(test)]
mod compact_tests;
