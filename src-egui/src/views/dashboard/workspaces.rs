//! Active workspaces: a
//! wrapping toolbar (title + count, search, status chips, group-by), then
//! collapsible groups of cards. Archived workspaces follow at the bottom.

use egui::{
    Align, Color32, Frame, Id, Layout, Margin, Rect, Sense, Stroke, StrokeKind, TextEdit, Ui, Vec2,
    pos2, vec2,
};

use claudette::model::ChatRole;

use crate::backend::Command;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{
    Button, paint_edge_highlight, paint_focus_ring, radius, text, truncated,
};
use crate::views::settings::sections::agents::repo_icon;
use crate::views::workspace_meta;

use super::model::{self, Entry, GroupBy, STATUS_FILTERS, StatusFilter};
use super::{
    Cx, baseline, mix_transparent, place, segmented_sm, segmented_sm_width, strip_markdown,
    text_width,
};

const SEARCH_MIN_W: f32 = 220.0;
const SEARCH_MAX_W: f32 = 320.0;

/// One item of the wrapping toolbar row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FlexItem {
    pub basis: f32,
    pub max: f32,
    pub grow: bool,
    pub height: f32,
    /// `margin-left: auto` (group-by sticks to the right edge).
    pub push_right: bool,
}

/// Lay a flex-wrap row out: items break onto new lines by their basis,
/// growable items take the line's free space up to their max. Returns
/// each item's rect relative to the origin, and the total height.
pub fn flex_wrap(items: &[FlexItem], width: f32, col_gap: f32, row_gap: f32) -> (Vec<Rect>, f32) {
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for (i, it) in items.iter().enumerate() {
        let basis = it.basis.min(width);
        match lines.last_mut() {
            Some(line) if used + col_gap + basis <= width => {
                line.push(i);
                used += col_gap + basis;
            }
            _ => {
                lines.push(vec![i]);
                used = basis;
            }
        }
    }
    let mut rects = vec![Rect::NOTHING; items.len()];
    let mut y = 0.0;
    for (li, line) in lines.iter().enumerate() {
        if li > 0 {
            y += row_gap;
        }
        let line_h = line.iter().map(|i| items[*i].height).fold(0.0, f32::max);
        let mut widths: Vec<f32> = line.iter().map(|i| items[*i].basis.min(width)).collect();
        let taken: f32 = widths.iter().sum::<f32>() + col_gap * (line.len() as f32 - 1.0);
        let mut free = (width - taken).max(0.0);
        for (k, i) in line.iter().enumerate() {
            if items[*i].grow && free > 0.0 {
                let add = (items[*i].max - widths[k]).clamp(0.0, free);
                widths[k] += add;
                free -= add;
            }
        }
        let mut x = 0.0;
        for (k, i) in line.iter().enumerate() {
            if items[*i].push_right {
                x += free;
                free = 0.0;
            }
            let h = items[*i].height;
            rects[*i] = Rect::from_min_size(pos2(x, y + (line_h - h) / 2.0), vec2(widths[k], h));
            x += widths[k] + col_gap;
        }
        y += line_h;
    }
    (rects, y)
}

fn chip_font() -> egui::FontId {
    sans(Type::Caption.size(), Weight::Medium)
}

fn count_font() -> egui::FontId {
    mono(Type::Meta.size(), Weight::Regular)
}

/// Filter chip width: 8px padding inside the 1px border, 4px gap before
/// the mono count.
fn chip_width(ui: &Ui, label: &str, count: usize) -> f32 {
    18.0 + text_width(ui, label, chip_font())
        + 4.0
        + text_width(ui, &count.to_string(), count_font())
}

/// Wrap chips (`gap: 4px`) into `width`; returns rects and height.
fn chip_layout(widths: &[f32], width: f32) -> (Vec<Rect>, f32) {
    let items: Vec<FlexItem> = widths
        .iter()
        .map(|w| FlexItem {
            basis: *w,
            max: *w,
            grow: false,
            height: 24.0,
            push_right: false,
        })
        .collect();
    flex_wrap(&items, width, 4.0, 4.0)
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, mut entries: Vec<Entry>) {
    let t = cx.t;
    model::sort_entries(&mut entries);
    let total = entries.len();
    if total == 0 {
        title_row(ui, t, 0, None);
        super::super::empty_state(ui, t, "No active workspaces. Create one to start an agent.");

        return;
    }
    let query = s.dashboard.query.clone();
    let counts = model::filter_counts(&entries, &query);
    let shown = model::filter_entries(&entries, &query, s.dashboard.filter);
    let repo_order: Vec<String> = s.repos.iter().map(|r| r.id.clone()).collect();
    let groups = model::group_entries(&shown, s.dashboard.group_by, &repo_order);

    // ---- toolbar
    let w = ui.available_width();
    let count_text = if s.dashboard.is_filtered() {
        tf(
            "dashboard",
            "workspaces_shown",
            &[("shown", &shown.len()), ("total", &total)],
        )
    } else {
        total.to_string()
    };
    let title_w = text_width(ui, tr("dashboard", "workspaces_title"), Type::Title.font())
        + text_width(ui, " ", Type::Title.font())
        + text_width(ui, &count_text, count_font());
    let chip_ws: Vec<f32> = STATUS_FILTERS
        .iter()
        .map(|f| chip_width(ui, f.label(), counts[f]))
        .collect();
    let chips_natural = chip_ws.iter().sum::<f32>() + 4.0 * (chip_ws.len() as f32 - 1.0);
    let (_, chips_h) = chip_layout(&chip_ws, chips_natural.min(w));
    let group_opts = [
        (GroupBy::Project, tr("dashboard", "group_project")),
        (GroupBy::Status, tr("dashboard", "group_status")),
        (GroupBy::None, tr("dashboard", "group_none")),
    ];
    let group_by_label = tr("dashboard", "group_by");
    let group_w =
        text_width(ui, group_by_label, chip_font()) + 8.0 + segmented_sm_width(ui, &group_opts);
    let items = [
        FlexItem {
            basis: title_w,
            max: title_w,
            grow: false,
            height: 22.0,
            push_right: false,
        },
        FlexItem {
            basis: SEARCH_MIN_W,
            max: SEARCH_MAX_W,
            grow: true,
            height: 32.0,
            push_right: false,
        },
        FlexItem {
            basis: chips_natural,
            max: chips_natural,
            grow: false,
            height: chips_h,
            push_right: false,
        },
        FlexItem {
            basis: group_w,
            max: group_w,
            grow: false,
            height: 28.0,
            push_right: true,
        },
    ];
    // Toolbar: gap 8px rows, 12px columns.
    let (rects, toolbar_h) = flex_wrap(&items, w, 12.0, 8.0);
    let (bar, _) = ui.allocate_exact_size(vec2(w, toolbar_h), Sense::hover());
    let at = |r: Rect| r.translate(bar.min.to_vec2());

    title_row_at(ui, t, at(rects[0]), &count_text);
    search(ui, s, t, at(rects[1]));
    let chips_rect = at(rects[2]);
    let (chip_rects, _) = chip_layout(&chip_ws, chips_rect.width());
    let chip_ids = STATUS_FILTERS.map(|f| ui.scope_id().with(("dash-chip", f)));
    for (i, f) in STATUS_FILTERS.iter().enumerate() {
        let r = chip_rects[i].translate(chips_rect.min.to_vec2());
        let on = s.dashboard.filter == *f;
        if chip(ui, t, chip_ids[i], r, f.label(), counts[f], on).clicked() {
            s.dashboard.filter = *f;
        }
    }
    if let Some(next) = rove(ui, &chip_ids) {
        s.dashboard.filter = STATUS_FILTERS[next];
    }
    let group_rect = at(rects[3]);
    place(ui, group_rect, Layout::left_to_right(Align::Center), |ui| {
        let g = ui
            .painter()
            .layout_no_wrap(group_by_label.into(), chip_font(), t.c.text_muted);
        let (lr, _) = ui.allocate_exact_size(vec2(g.size().x, 28.0), Sense::hover());
        ui.painter().galley(
            pos2(lr.left(), lr.center().y - g.size().y / 2.0),
            g,
            t.c.text_muted,
        );
        ui.add_space(8.0);
        let mut gb = s.dashboard.group_by;
        if segmented_sm(ui, t, &mut gb, &group_opts).changed() {
            s.dashboard.group_by = gb;
        }
    });

    // ---- groups (gap 16)
    if groups.is_empty() {
        ui.add_space(16.0);
        empty_filtered(ui, s, t);
    }
    let show_repo = s.dashboard.group_by != GroupBy::Project;
    for g in &groups {
        ui.add_space(16.0);
        let open = s.dashboard.is_open(&g.key);
        if s.dashboard.group_by != GroupBy::None {
            let total = g
                .entries
                .iter()
                .map(|e| s.dashboard.analytics.costs.get(&e.id).copied())
                .sum::<Option<f64>>();
            let range = super::analytics::range_text(s.metrics_range);
            if group_header(ui, t, g, s.dashboard.group_by, open, total, range).clicked() {
                s.dashboard.toggle(&g.key);
            }
            if open {
                ui.add_space(12.0);
            }
        }
        if open {
            cards(ui, s, t, &g.entries, show_repo);
        }
    }
}

fn title_row(ui: &mut Ui, t: &ThemeTokens, total: usize, _filtered: Option<usize>) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 22.0), Sense::hover());
    title_row_at(ui, t, r, &total.to_string());
    ui.add_space(16.0);
}

/// Section title + count (mono meta, muted).
fn title_row_at(ui: &mut Ui, t: &ThemeTokens, r: Rect, count: &str) {
    let p = ui.painter();
    let tg = p.layout_no_wrap(
        tr("dashboard", "workspaces_title").into(),
        Type::Title.font(),
        t.c.text_primary,
    );
    let sp = text_width(ui, " ", Type::Title.font());
    let tw = tg.size().x;
    let ty = r.center().y - tg.size().y / 2.0;
    let base = ty + baseline(&tg);
    p.galley(pos2(r.left(), ty), tg, t.c.text_primary);
    let cg = p.layout_no_wrap(count.into(), count_font(), t.c.text_muted);
    let ca = baseline(&cg);
    p.galley(pos2(r.left() + tw + sp, base - ca), cg, t.c.text_muted);
}

/// Search input: 32px, 30px left padding for the 14px icon at 10px,
/// `--divider` border, radius sm, `--hover-bg-subtle` fill.
fn search(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, r: Rect) {
    let id = Id::unique("dashboard-search");
    let focused = ui.memory(|m| m.has_focus(id));
    let p = ui.painter().clone();
    p.rect(
        r,
        radius(t.radii.sm),
        t.c.hover_bg_subtle,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    icons::paint(
        &p,
        Rect::from_min_size(pos2(r.left() + 10.0, r.center().y - 7.0), Vec2::splat(14.0)),
        "search",
        t.c.text_muted,
    );
    // The search field's cancel button.
    let clear = !s.dashboard.query.is_empty();
    let input = Rect::from_min_max(
        pos2(r.left() + 30.0, r.top()),
        pos2(r.right() - if clear { 28.0 } else { 10.0 }, r.bottom()),
    );
    if clear {
        let at = Rect::from_center_size(pos2(r.right() - 16.0, r.center().y), Vec2::splat(14.0));
        let resp = ui
            .interact(at, id.with("clear"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Clear search"));
        p.circle_filled(at.center(), 7.0, t.c.text_muted);
        icons::paint(&p, at.shrink(2.0), "close", t.c.app_bg);
        if resp.clicked() {
            s.dashboard.query.clear();
        }
    }
    place(ui, input, Layout::left_to_right(Align::Center), |ui| {
        ui.add(
            TextEdit::singleline(&mut s.dashboard.query)
                .id(id)
                .frame(Frame::NONE)
                .margin(Margin::ZERO)
                .desired_width(input.width())
                .font(sans(Type::Body.size(), Weight::Regular))
                .text_color(t.c.text_primary)
                .hint_text(text(
                    tr("dashboard", "search_placeholder"),
                    Type::Body,
                    t.c.text_dim,
                )),
        );
    });
    if focused {
        paint_focus_ring(&p, r, t.radii.sm, t);
    }
}

/// A filter chip (tag): 24px, radius xs, `--border-subtle`; selected is a
/// 10% primary wash with no border.
/// The radio-group keys: arrows, Home and End move focus and select.
fn rove(ui: &mut Ui, ids: &[Id]) -> Option<usize> {
    let count = ids.len();
    let current = ui
        .memory(|m| m.focused())
        .and_then(|f| ids.iter().position(|id| *id == f))?;
    // Keep egui's spatial navigation from taking the arrows first.
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            ids[current],
            egui::EventFilter {
                horizontal_arrows: true,
                vertical_arrows: true,
                ..Default::default()
            },
        );
    });
    let next = ui.input_mut(|i| {
        use egui::{Key, Modifiers};
        [
            (Key::ArrowRight, (current + 1) % count),
            (Key::ArrowDown, (current + 1) % count),
            (Key::ArrowLeft, (current + count - 1) % count),
            (Key::ArrowUp, (current + count - 1) % count),
            (Key::Home, 0),
            (Key::End, count - 1),
        ]
        .into_iter()
        .find_map(|(key, to)| i.consume_key(Modifiers::NONE, key).then_some(to))
    })?;
    ui.memory_mut(|m| m.request_focus(ids[next]));
    Some(next)
}

fn chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: Id,
    r: Rect,
    label: &str,
    count: usize,
    on: bool,
) -> egui::Response {
    // Only the checked chip is a tab stop; the arrows reach the others.
    let sense = if on { Sense::click() } else { Sense::CLICK };
    let resp = ui
        .interact(r, id, sense)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        let group = tr("dashboard", "status_filter_label");
        let name = format!("{group}: {label} ({count})");
        egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name)
    });
    let hovered = resp.hovered();
    let p = ui.painter();
    let (bg, border, fg) = if on {
        (
            mix_transparent(t.c.text_primary, 0.10),
            Color32::TRANSPARENT,
            t.c.text_primary,
        )
    } else if hovered {
        (t.c.hover_bg, t.c.border_subtle, t.c.text_primary)
    } else {
        (Color32::TRANSPARENT, t.c.border_subtle, t.c.text_muted)
    };
    p.rect(
        r,
        radius(t.radii.xs),
        bg,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    let lg = p.layout_no_wrap(label.into(), chip_font(), fg);
    let lw = lg.size().x;
    let ly = r.center().y - lg.size().y / 2.0;
    let base = ly + baseline(&lg);
    p.galley(pos2(r.left() + 9.0, ly), lg, fg);
    let cc = if on { fg } else { t.c.text_dim };
    let cg = p.layout_no_wrap(count.to_string(), count_font(), cc);
    let ca = baseline(&cg);
    p.galley(pos2(r.left() + 9.0 + lw + 4.0, base - ca), cg, cc);
    if resp.has_focus() {
        paint_focus_ring(p, r, t.radii.xs, t);
    }
    resp
}

fn empty_filtered(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let w = ui.available_width();
    let filtered = s.dashboard.is_filtered();
    let h = 32.0 * 2.0 + 20.0 + if filtered { 8.0 + 26.0 } else { 0.0 };
    let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let p = ui.painter().clone();
    // `1px dashed --divider`; egui has no dashed rect, so dash each edge.
    let stroke = Stroke::new(1.0, t.c.divider);
    for (a, b) in [
        (r.left_top(), r.right_top()),
        (r.right_top(), r.right_bottom()),
        (r.right_bottom(), r.left_bottom()),
        (r.left_bottom(), r.left_top()),
    ] {
        p.extend(egui::Shape::dashed_line(&[a, b], stroke, 3.0, 3.0));
    }
    let g = p.layout_no_wrap(
        tr("dashboard", "empty_filtered").into(),
        Type::Body.font(),
        t.c.text_muted,
    );
    p.galley(
        pos2(r.center().x - g.size().x / 2.0, r.top() + 32.0),
        g,
        t.c.text_muted,
    );
    if filtered {
        let bw = 16.0
            + text_width(
                ui,
                tr("dashboard", "clear_filters"),
                sans(Type::Caption.size(), Weight::Medium),
            );
        let br = Rect::from_min_size(
            pos2(r.center().x - bw / 2.0, r.top() + 32.0 + 28.0),
            vec2(bw, 26.0),
        );
        let clicked = place(ui, br, Layout::left_to_right(Align::Center), |ui| {
            Button::new(tr("dashboard", "clear_filters"))
                .small()
                .show(ui, t)
                .clicked()
        });
        if clicked {
            s.dashboard.query.clear();
            s.dashboard.filter = StatusFilter::All;
        }
    }
}

fn state_title(group_by: GroupBy, g: &model::Group) -> String {
    match group_by {
        GroupBy::Status => {
            if g.key == "stopped" {
                // Same word as the chip that filters to this group.
                tr("dashboard", "filter_failed").into()
            } else {
                model::STATUS_ORDER
                    .iter()
                    .find(|s| model::status_key(**s) == g.key)
                    .map(|s| s.label().to_string())
                    .unwrap_or_else(|| g.title.clone())
            }
        }
        _ => g.title.clone(),
    }
}

fn summary_word(s: AgentState, n: usize) -> Option<String> {
    let key = match s {
        AgentState::Running => "summary_running",
        AgentState::NeedsYou => "summary_needs_you",
        AgentState::Plan => "summary_plan",
        AgentState::Done => "summary_done",
        AgentState::Stopped => "summary_stopped",
        _ => return None,
    };
    Some(tf("dashboard", key, &[("count", &n)]))
}

/// Group header: 32px min, 0 4px padding, bottom divider; chevron,
/// title (body 600), mono count, per-status summary.
fn group_header(
    ui: &mut Ui,
    t: &ThemeTokens,
    g: &model::Group,
    group_by: GroupBy,
    open: bool,
    total: Option<f64>,
    range: &str,
) -> egui::Response {
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter().clone();
    p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
    let cy = r.center().y - 0.5;
    let mut x = r.left() + 4.0;
    let chev = Rect::from_min_size(pos2(x, cy - 7.0), Vec2::splat(14.0));
    icons::paint(
        &p,
        chev,
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        t.c.text_muted,
    );
    x += 14.0 + 10.0;
    let title = p.layout_no_wrap(
        state_title(group_by, g),
        sans(Type::Body.size(), Weight::SemiBold),
        t.c.text_primary,
    );
    let ty = cy - title.size().y / 2.0;
    let base = ty + baseline(&title);
    let tw = title.size().x;
    p.galley(pos2(x, ty), title, t.c.text_primary);
    x += tw + 10.0;
    let cg = p.layout_no_wrap(g.entries.len().to_string(), count_font(), t.c.text_muted);
    let ca = baseline(&cg);
    let cw = cg.size().x;
    p.galley(pos2(x, base - ca), cg, t.c.text_muted);
    x += cw + 10.0;
    if group_by == GroupBy::Project {
        x += 8.0;
        for (state, n) in &g.summary {
            let Some(word) = summary_word(*state, *n) else {
                continue;
            };
            let side = GlyphSize::X1.side();
            let gr = Rect::from_min_size(pos2(x, cy - side / 2.0), Vec2::splat(side));
            agent_status::paint(ui, gr, t, *state, GlyphSize::X1, true);
            x += side + 6.0;
            let sg = p.layout_no_wrap(
                word,
                sans(Type::Caption.size(), Weight::Regular),
                t.c.text_muted,
            );
            let sw = sg.size().x;
            p.galley(pos2(x, cy - sg.size().y / 2.0), sg, t.c.text_muted);
            x += sw + 12.0;
        }
    } else if group_by == GroupBy::Status && g.key == "sleeping" {
        let summary = match model::oldest_age_days(&g.entries, chrono::Utc::now()) {
            Some(days) => tf(
                "dashboard",
                "group_sleeping_summary_oldest",
                &[("count", &days)],
            ),
            None => tr("dashboard", "group_sleeping_summary").into(),
        };
        let sg = p.layout_no_wrap(
            summary,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_muted,
        );
        p.galley(pos2(x + 8.0, cy - sg.size().y / 2.0), sg, t.c.text_muted);
    }
    if let Some(cost) = total {
        let label = crate::format::format_cost(cost);
        let font = mono(12.0, Weight::Regular);
        if x + text_width(ui, &label, font.clone()) + 8.0 < r.right() {
            let cost = p.text(
                pos2(r.right() - 4.0, cy),
                egui::Align2::RIGHT_CENTER,
                label,
                font,
                t.c.text_muted,
            );
            if ui.rect_contains_pointer(cost) {
                let tip = tf("dashboard", "group_cost_title", &[("range", &range)]);
                resp.clone().on_hover_text(tip);
            }
        }
    }
    if resp.has_focus() {
        paint_focus_ring(&p, r, 0.0, t);
    }
    resp
}

fn state_color(t: &ThemeTokens, s: AgentState) -> Color32 {
    match s {
        AgentState::Running => t.c.accent_text,
        AgentState::NeedsYou => t.c.badge_ask,
        AgentState::Plan => t.c.badge_plan,
        AgentState::Done => t.c.badge_done,
        AgentState::Stopped => t.c.status_stopped,
        AgentState::Idle => t.c.text_muted,
        AgentState::Sleeping => t.c.text_dim,
    }
}

/// The card grid: columns at least 280px, gap 16.
pub(super) const CARD_HEIGHT: f32 = 181.;

pub fn card_columns(width: f32) -> usize {
    (((width + 16.0) / (280.0 + 16.0)).floor() as usize).max(1)
}

/// A workspace card: header (glyph, name, PR, state word), mono
/// repo · branch line, two-line last message.
pub(super) fn cards(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    list: &[Entry],
    show_repo: bool,
) {
    let gap = 16.0;
    let avail = ui.available_width();
    let cols = card_columns(avail);
    let card_w = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
    // 34px border/padding, 22px header, 20px branch, 40px message,
    // three 12px gaps and the 29px footer. Reserve it even while loading.
    let card_h = CARD_HEIGHT;
    let models = std::cell::OnceCell::new();
    resolve_bases(s, list);
    for (ri, row) in list.chunks(cols).enumerate() {
        if ri > 0 {
            ui.add_space(gap);
        }
        let (row_rect, _) = ui.allocate_exact_size(vec2(avail, card_h), Sense::hover());
        for (i, e) in row.iter().enumerate() {
            let rect = Rect::from_min_size(
                pos2(row_rect.left() + i as f32 * (card_w + gap), row_rect.top()),
                vec2(card_w, card_h),
            );
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let model = s
                .active_session_id(&e.id)
                .and_then(|id| crate::views::chat::session_model_label(s, id, &models));
            if card(ui, s, t, rect, e, show_repo, model.as_deref()).clicked() {
                s.act(Action::SelectWorkspace(e.id.clone()));
            }
        }
    }
}

/// Ask once for each shown project's base branch; otherwise they are only
/// resolved on first selection.
fn resolve_bases(s: &mut AppState, list: &[Entry]) {
    for e in list {
        let known = s.base_branches.contains_key(&e.repo_id)
            || s.repo(&e.repo_id)
                .is_none_or(|r| r.base_branch.as_ref().is_some_and(|b| !b.is_empty()));
        // A paired machine sends its own with its projects.
        if known || crate::remote_state::machine_name(s, &e.id).is_some() {
            continue;
        }
        // Placeholder until resolved, so the lookup runs once.
        s.base_branches.insert(e.repo_id.clone(), String::new());
        s.send(Command::ResolveBaseBranch {
            repo_id: e.repo_id.clone(),
        });
    }
}

/// Ask once for one project's base branch, when the page has no cards to do it.
pub(in crate::views) fn resolve_base(s: &mut AppState, repo_id: &str) {
    if !s.base_branches.contains_key(repo_id) {
        // Placeholder until resolved, so the lookup runs once.
        s.base_branches.insert(repo_id.to_owned(), String::new());
        s.send(Command::ResolveBaseBranch {
            repo_id: repo_id.to_owned(),
        });
    }
}

fn card_base<'a>(configured: Option<&'a str>, resolved: Option<&'a str>) -> Option<&'a str> {
    configured
        .filter(|name| !name.is_empty())
        .map(|name| name.strip_prefix("origin/").unwrap_or(name))
        .or_else(|| resolved.filter(|name| !name.is_empty()))
}

fn card(
    ui: &mut Ui,
    s: &AppState,
    t: &ThemeTokens,
    rect: Rect,
    e: &Entry,
    show_repo: bool,
    model: Option<&str>,
) -> egui::Response {
    let resp = ui
        .interact(
            rect,
            ui.scope_id().with(("dash-card", &e.id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let p = ui.painter().clone();
    let r = t.radii.lg;
    // Hover: `color-mix(surface-raised, text-primary 4%)`.
    let fill = if resp.hovered() {
        crate::ui::primitives::lerp_color(t.c.surface_raised, t.c.text_primary, 0.04)
    } else {
        t.c.surface_raised
    };
    p.rect(
        rect,
        radius(r),
        fill,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    paint_edge_highlight(&p, rect, r, t.c.edge_highlight);
    let inner = rect.shrink(17.0);

    // Header row (22px): glyph, name, PR tag at rest, state word.
    let cy = inner.top() + 11.0;
    let side = GlyphSize::X1.side();
    let gr = Rect::from_min_size(pos2(inner.left(), cy - side / 2.0), Vec2::splat(side));
    agent_status::paint(ui, gr, t, e.status, GlyphSize::X1, true);
    let elapsed = (e.status == AgentState::Running)
        .then(|| workspace_meta::elapsed(ui.ctx(), s, &e.id))
        .flatten();
    let word = match elapsed {
        Some(elapsed) => tf(
            "dashboard",
            "card_state_elapsed",
            &[("state", &e.status.label()), ("elapsed", &elapsed)],
        ),
        None => e.status.label().into(),
    };
    let state = p.layout_no_wrap(word, Type::Micro.font(), state_color(t, e.status));
    let sw = state.size().x;
    p.galley(
        pos2(inner.right() - sw, cy - state.size().y / 2.0),
        state,
        state_color(t, e.status),
    );
    let mut name_right = inner.right() - sw - 10.0;
    let at_rest = !matches!(
        e.status,
        AgentState::Running | AgentState::NeedsYou | AgentState::Plan | AgentState::Done
    );
    if at_rest
        && let Some(pr) = s.pr.get(&e.id)
        && let Some(tag) = workspace_meta::pr_tag(pr)
    {
        let color = if tag.failing {
            t.c.status_stopped
        } else {
            t.c.text_muted
        };
        let number = pr.number.map_or_else(String::new, |n| format!("#{n}"));
        let pg = p.layout_no_wrap(number, count_font(), color);
        let pw = 14.
            + if pr.number.is_some() {
                4. + pg.size().x
            } else {
                0.
            };
        let r = Rect::from_min_size(pos2(name_right - pw, cy - 9.), vec2(pw, 18.));
        let glyph = Rect::from_center_size(r.left_center() + vec2(7., 0.), Vec2::splat(14.));
        icons::paint(&p, glyph, tag.glyph, color);
        p.galley(pos2(r.left() + 18., cy - pg.size().y / 2.0), pg, color);
        if ui.rect_contains_pointer(r) {
            resp.clone().on_hover_text(tag.title);
        }
        name_right -= pw + 10.0;
    }
    let nx = gr.right() + 10.0;
    let ng = truncated(
        ui,
        &e.name,
        Type::Title.font(),
        t.c.text_primary,
        name_right - nx,
    );
    p.galley(pos2(nx, cy - ng.size().y / 2.0), ng, t.c.text_primary);

    // Sub line: [repo ·] branch, mono code, muted.
    let y2 = inner.top() + 22.0 + 12.0;
    let code = mono(Type::Code.size(), Weight::Regular);
    let mut job = egui::text::LayoutJob::default();
    let fmt = |c: Color32| egui::TextFormat {
        font_id: code.clone(),
        color: c,
        ..Default::default()
    };
    // The project's own icon leads the line when it names the project.
    let icon = show_repo
        .then(|| s.repo(&e.repo_id).and_then(|r| r.icon.as_deref()))
        .flatten()
        .filter(|i| !i.is_empty());
    let lead = if icon.is_some() { 16. } else { 0. };
    if show_repo {
        let repo = if e.repo_name.is_empty() {
            tr("common", "dashboard_unknown_repo")
        } else {
            &e.repo_name
        };
        job.append(repo, 0.0, fmt(t.c.text_muted));
        job.append("·", 6.0, fmt(t.c.text_dim));
        job.append(&e.branch, 6.0, fmt(t.c.text_muted));
    } else {
        job.append(&e.branch, 0.0, fmt(t.c.text_muted));
    }
    let base = card_base(
        s.repo(&e.repo_id).and_then(|r| r.base_branch.as_deref()),
        s.base_branches.get(&e.repo_id).map(String::as_str),
    );
    // Keep the separator and target visible when the branch is long.
    let tail = base.map(|name| {
        let mut tail = egui::text::LayoutJob::default();
        tail.append(">", 0.0, fmt(t.c.text_dim));
        tail.append(name, 6.0, fmt(t.c.text_dim));
        tail.wrap = egui::text::TextWrapping {
            max_width: (inner.width() - 24.0).max(1.0),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        ui.fonts_mut(|f| f.layout_job(tail))
    });
    // Remote badge: the machine a paired workspace is on.
    let badge = crate::remote_state::machine_name(s, &e.id).map(|name| {
        truncated(
            ui,
            name,
            Type::Micro.font(),
            t.c.text_muted,
            inner.width() * 0.4,
        )
    });
    let reserved = tail.as_ref().map_or(0.0, |g| g.size().x + 6.0)
        + badge.as_ref().map_or(0.0, |g| g.size().x + 34.0);
    job.wrap = egui::text::TextWrapping {
        max_width: (inner.width() - reserved - lead).max(1.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let sub = ui.fonts_mut(|f| f.layout_job(job));
    let y = y2 + (20.0 - sub.size().y) / 2.0;
    if let Some(icon) = icon {
        let r = Rect::from_center_size(pos2(inner.left() + 6., y2 + 10.), Vec2::splat(12.));
        repo_icon::paint(&p, r, icon, t.c.text_muted);
    }
    let mut x = inner.left() + lead + sub.size().x + 6.0;
    if let Some(tail) = tail {
        let w = tail.size().x;
        p.galley(pos2(x, y), tail, t.c.text_dim);
        x += w + 6.0;
    }
    if let Some(name) = badge {
        let r = Rect::from_min_size(pos2(x, y2 + 2.0), vec2(name.size().x + 28.0, 16.0));
        p.rect_filled(r, radius(t.radii.xs), t.c.hover_bg);
        let glyph = Rect::from_center_size(r.left_center() + vec2(12.0, 0.0), Vec2::splat(12.0));
        icons::paint(&p, glyph, "web", t.c.text_muted);
        p.galley(
            pos2(r.left() + 22.0, r.center().y - name.size().y / 2.0),
            name,
            t.c.text_muted,
        );
    }
    p.galley(pos2(inner.left() + lead, y), sub, t.c.text_muted);

    // Last message: role in primary 500, then the preview, two lines.
    let y3 = y2 + 20.0 + 12.0;
    let body = sans(Type::Body.size(), Weight::Regular);
    let mut job = egui::text::LayoutJob::default();
    match s.last_messages.get(&e.id) {
        Some(m) => {
            let role = match m.role {
                ChatRole::User => "dashboard_role_user",
                ChatRole::Assistant => "dashboard_role_assistant",
                ChatRole::System => "dashboard_role_system",
            };
            let role = tr("common", role);
            job.append(
                &format!("{role}:"),
                0.0,
                egui::TextFormat {
                    font_id: sans(Type::Body.size(), Weight::Medium),
                    color: t.c.text_primary,
                    line_height: Some(20.0),
                    ..Default::default()
                },
            );
            let preview = strip_markdown(&m.content);
            let short: String = preview.chars().take(160).collect();
            let more = if preview.chars().count() > 160 {
                "..."
            } else {
                ""
            };
            job.append(
                &format!(" {short}{more}"),
                0.0,
                egui::TextFormat {
                    font_id: body,
                    color: t.c.text_muted,
                    line_height: Some(20.0),
                    ..Default::default()
                },
            );
        }
        None => job.append(
            tr("common", "dashboard_no_messages"),
            0.0,
            egui::TextFormat {
                font_id: body,
                color: t.c.text_dim,
                line_height: Some(20.0),
                ..Default::default()
            },
        ),
    }
    job.wrap = egui::text::TextWrapping {
        max_width: inner.width(),
        max_rows: 2,
        break_anywhere: false,
        overflow_character: Some('…'),
    };
    let lg = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(pos2(inner.left(), y3), lg, t.c.text_muted);
    super::card_footer::paint(ui, s, t, inner, &e.id, model);
    if resp.has_focus() {
        paint_focus_ring(&p, rect, r, t);
    }
    resp
}

/// Archived workspaces, folded, below the active ones, with Restore.
pub(super) fn archived(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let list: Vec<_> = s
        .archived_workspaces()
        .filter(|w| {
            s.sidebar
                .project
                .as_ref()
                .is_none_or(|id| &w.repository_id == id)
        })
        .map(|w| (w.id.clone(), w.name.clone(), w.branch_name.clone()))
        .collect();
    if list.is_empty() {
        return;
    }
    let scoped = s.sidebar.project.is_some();
    let row_height = if ui.available_width() < 320. {
        54.
    } else {
        42.
    };
    if scoped {
        // WelcomeEmptyState grows to fill the scroll body above this section.
        let rows = if s.archived_open {
            8. + (row_height + 4.) * list.len() as f32
        } else {
            0.
        };
        ui.add_space((ui.available_height() - 41. - rows).max(0.));
    } else {
        ui.add_space(24.);
    }
    let line = ui.available_rect_before_wrap();
    let p = ui.painter().clone();
    p.hline(
        line.expand(if scoped { 20. } else { 0. }).x_range(),
        line.top() + 0.5,
        Stroke::new(1., t.c.divider),
    );
    ui.add_space(17.);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::click());
    let color = if resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    let cy = rect.center().y;
    icons::paint(
        &p,
        Rect::from_min_size(pos2(rect.left(), cy - 7.0), Vec2::splat(14.0)),
        if s.archived_open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        color,
    );
    icons::paint(
        &p,
        Rect::from_center_size(pos2(rect.left() + 29., cy), Vec2::splat(14.)),
        "archive",
        t.c.text_dim,
    );
    let tg = p.layout_no_wrap(
        tr("common", "dashboard_archived").into(),
        Type::Title.font(),
        t.c.text_primary,
    );
    let tw = tg.size().x;
    p.galley(
        pos2(rect.left() + 44.0, cy - tg.size().y / 2.0),
        tg,
        t.c.text_primary,
    );
    p.text(
        pos2(rect.left() + 52.0 + tw, cy),
        egui::Align2::LEFT_CENTER,
        list.len().to_string(),
        count_font(),
        t.c.text_muted,
    );
    if let Some(repo) = s.sidebar.project.clone() {
        let label = tr("common", "dashboard_clean_up");
        let g = truncated(
            ui,
            label,
            sans(11., Weight::Medium),
            t.c.text_muted,
            (rect.width() - tw - 100.).max(14.),
        );
        let r = Rect::from_center_size(
            pos2(rect.right() - g.size().x / 2. - 10., cy),
            vec2(g.size().x + 20., 24.),
        );
        let cleanup = ui.interact(r, resp.id.with("cleanup"), Sense::click());
        if cleanup.hovered() {
            p.rect_filled(r, 5., t.c.hover_bg);
        }
        p.rect_stroke(r, 5., Stroke::new(1., t.c.divider), StrokeKind::Inside);
        p.galley(r.center() - g.size() / 2., g, t.c.text_muted);
        if cleanup
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label)
            .clicked()
        {
            crate::cleanup::open(s, Some(repo));
        }
    }
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        s.archived_open = !s.archived_open;
    }
    if !s.archived_open {
        return;
    }
    ui.add_space(12.0);
    for (index, (id, name, branch)) in list.into_iter().enumerate() {
        if index > 0 {
            ui.add_space(4.);
        }
        let (rect, row) =
            ui.allocate_exact_size(vec2(ui.available_width(), row_height), Sense::click());
        // The sidebar's workspace menu (Restore / Delete for archived rows).
        crate::ui::menu::context(&row, t, |ui| {
            crate::views::sidebar_menu::show_menu(ui, s, t, &id)
        });
        let p = ui.painter().clone();
        p.rect(
            rect,
            radius(6.0),
            t.c.hover_bg_subtle,
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Inside,
        );
        let restore = tr("common", "dashboard_restore");
        let font = sans(11., Weight::Medium);
        let button_w =
            (text_width(ui, restore, font.clone()) + 40.).min((rect.width() - 72.).max(40.));
        let btn = Rect::from_center_size(
            pos2(rect.right() - 13. - button_w / 2., rect.center().y),
            vec2(button_w, 24.),
        );
        let left = rect.left() + 13.;
        let end = btn.left() - 12.;
        let budget = (end - left).max(1.);
        let stack = row_height > 42.;
        let ng = truncated(
            ui,
            &name,
            sans(13., Weight::Medium),
            t.c.text_muted,
            if stack {
                budget
            } else {
                (budget - 28.).max(1.) * 0.55
            },
        );
        let bx = if stack {
            left
        } else {
            left + ng.size().x + 12.
        };
        let by = rect.center().y + if stack { 10. } else { 0. };
        let bg = truncated(
            ui,
            &branch,
            mono(11., Weight::Regular),
            t.c.text_dim,
            (end - bx - 16.).max(1.),
        );
        if ng.elided || bg.elided {
            row.clone().on_hover_text(format!("{name}\n{branch}"));
        }
        p.galley(
            pos2(
                left,
                rect.center().y - ng.size().y / 2. - if stack { 9. } else { 0. },
            ),
            ng,
            t.c.text_muted,
        );
        icons::paint(
            &p,
            Rect::from_center_size(pos2(bx + 6., by), Vec2::splat(12.)),
            "branch",
            t.c.text_dim,
        );
        p.galley(pos2(bx + 16., by - bg.size().y / 2.), bg, t.c.text_dim);
        let enabled = !s.ws_ops.restoring() && !s.ws_ops.in_flight(&id);
        let action = ui.interact(
            btn,
            row.id.with("restore"),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let color = if !enabled {
            t.c.text_faint
        } else if action.hovered() {
            p.rect_filled(btn, 5., t.c.hover_bg);
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        p.rect_stroke(btn, 5., Stroke::new(1., t.c.divider), StrokeKind::Inside);
        icons::paint(
            &p,
            Rect::from_center_size(btn.left_center() + vec2(18., 0.), Vec2::splat(14.)),
            "reset",
            color,
        );
        let g = truncated(ui, restore, font, color, (button_w - 39.).max(1.));
        p.galley(
            pos2(btn.left() + 29., btn.center().y - g.size().y / 2.),
            g,
            color,
        );
        if enabled
            && action
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tf("common", "dashboard_restore_named", &[("name", &name)]))
                .clicked()
        {
            s.act(Action::RestoreWorkspace(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_base_prefers_repository_settings_and_skips_pending_lookups() {
        assert_eq!(card_base(Some("origin/main"), Some("old")), Some("main"));
        assert_eq!(card_base(Some("upstream/dev"), None), Some("upstream/dev"));
        assert_eq!(card_base(None, Some("trunk")), Some("trunk"));
        assert_eq!(card_base(None, Some("")), None);
    }

    fn item(basis: f32, max: f32, grow: bool, h: f32, push: bool) -> FlexItem {
        FlexItem {
            basis,
            max,
            grow,
            height: h,
            push_right: push,
        }
    }

    #[test]
    fn toolbar_wraps_at_narrow_widths() {
        // 716px wide: title + search share a line (search grows to 320),
        // the chips take line two and group-by wraps to the right of line 3.
        let items = [
            item(140.0, 140.0, false, 22.0, false),
            item(220.0, 320.0, true, 32.0, false),
            item(506.0, 506.0, false, 24.0, false),
            item(228.0, 228.0, false, 28.0, true),
        ];
        let (r, h) = flex_wrap(&items, 716.0, 12.0, 8.0);
        assert_eq!(r[1].width(), 320.0);
        assert_eq!(r[1].left(), 152.0);
        assert_eq!(r[0].top(), 5.0);
        assert_eq!(r[2].top(), 40.0);
        assert_eq!(r[3].top(), 72.0);
        assert_eq!(r[3].right(), 716.0);
        assert_eq!(h, 100.0);
    }

    #[test]
    fn arrows_move_focus_and_selection_between_chips() {
        let ctx = egui::Context::default();
        let ids = [Id::unique("a"), Id::unique("b"), Id::unique("c")];
        let mut picked = Vec::new();
        ctx.memory_mut(|m| m.request_focus(ids[0]));
        for key in [None, Some(egui::Key::ArrowLeft), Some(egui::Key::Home)] {
            let events = key
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: Default::default(),
                })
                .into_iter()
                .collect();
            let mut out = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    for id in ids {
                        ui.interact(
                            Rect::from_min_size(egui::Pos2::ZERO, Vec2::splat(9.)),
                            id,
                            Sense::click(),
                        );
                    }
                    picked.extend(rove(ui, &ids));
                },
            );
            out.textures_delta.clear();
        }
        assert_eq!(picked, [2, 0]);
    }

    #[test]
    fn cards_show_elapsed_time_and_the_pr_tag_at_rest() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = AppState::default();
        let mut turn = crate::state::LiveTurn::new("run".into());
        turn.started -= std::time::Duration::from_secs(120);
        s.live.insert("c".into(), turn);
        let pr = crate::backend::PrSummary {
            number: Some(7),
            state: Some("open".into()),
            ..Default::default()
        };
        s.pr.insert("rest".into(), pr.clone());
        s.pr.insert("run".into(), pr);
        let entry = |id: &str, status| Entry {
            id: id.into(),
            name: id.into(),
            branch: "b".into(),
            repo_id: "r".into(),
            repo_name: "Project".into(),
            status,
            last_used: String::new(),
        };
        let list = [
            entry("run", AgentState::Running),
            entry("rest", AgentState::Idle),
        ];
        let mut out = ctx.run_ui(Default::default(), |ui| {
            cards(ui, &mut s, &t, &list, true);
        });
        out.textures_delta.clear();
        let texts: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|c| match &c.shape {
                egui::Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&"Running · 2m"), "{texts:?}");
        assert_eq!(texts.iter().filter(|t| **t == "#7").count(), 1);
    }

    #[test]
    fn card_grid_auto_fills_280px() {
        assert_eq!(card_columns(716.0), 2);
        assert_eq!(card_columns(250.0), 1);
        assert_eq!(card_columns(1200.0), 4);
    }
}
