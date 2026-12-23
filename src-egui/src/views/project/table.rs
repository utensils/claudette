//! The pull request table. The workspace column stays pinned at the right
//! edge; the others scroll sideways when the window is narrow.

use std::collections::HashSet;

use claudette::scm::types::{PrState, PullRequest};
use egui::{
    Align, Color32, CursorIcon, Id, Key, Layout, Modifiers, Rect, Sense, Stroke, StrokeKind, Ui,
    UiBuilder, Vec2, pos2, vec2,
};

use super::view::View;
use crate::format::format_churn;
use crate::i18n::{t as tr, tf};
use crate::project::pulls::{
    self, Checks, Person, PersonState, ReviewSummary, Reviewer, checks_summary, is_web_url,
};
use crate::project::review::Links;
use crate::project::time::format_age;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{paint_focus_ring, radius, truncated};

const PIN: f32 = 240.0;
const MIN_WIDTH: f32 = 860.0;
const HEAD: f32 = 34.0;
/// How far past the edge a row still has its controls.
const REACH: f32 = 96.0;
const PAD_X: f32 = 12.0;
const PAD_Y: f32 = 11.0;
/// Badges shown beside the author before the rest fold into "+N".
const SHOWN: usize = 4;
const AVATAR: f32 = 24.0;

/// Column widths left of the pinned one, padding included.
#[derive(Debug, Clone, Copy)]
struct Columns {
    title: f32,
    people: f32,
    review: f32,
    updated: f32,
}

impl Columns {
    fn total(self) -> f32 {
        self.title + self.people + self.review + self.updated
    }

    /// `width` is the table's box, `natural` what the three middle columns
    /// need, then the least the review column wraps to. The title takes 46%,
    /// less when they need the room; in a narrow box it gives way first, so
    /// the next column still shows.
    fn fit(width: f32, natural: [f32; 4]) -> Self {
        let table = width.max(MIN_WIDTH);
        let rest: f32 = natural[..3].iter().sum();
        // The review column wraps before the title gives up any of its 46%.
        let review_least = natural[1].min(natural[3]);
        let tight = rest - natural[1] + review_least;
        // First column: 16px outer padding instead of 12.
        let pad = 16.0 + PAD_X;
        let title = if width <= 720.0 {
            (width - PIN - 150.0).clamp(160.0, 280.0) + pad
        } else {
            let least = (width - PIN - 48.0).clamp(160.0, 280.0) + pad;
            (table * 0.46).min(table - PIN - tight).max(least)
        };
        let extra = (table - PIN - title - rest).max(0.0);
        let share = |w: f32| w + extra * w / rest.max(1.0);
        let short = (rest - (table - PIN - title)).clamp(0.0, natural[1] - review_least);
        Columns {
            title,
            people: share(natural[0]),
            review: share(natural[1]) - short,
            updated: share(natural[2]),
        }
    }
}

fn text_width(ui: &Ui, text: &str, font: egui::FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

fn names(people: &[Reviewer]) -> String {
    people
        .iter()
        .map(|r| {
            if r.is_you {
                tr("common", "pr_you")
            } else {
                r.name.as_str()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn approvals(count: usize) -> String {
    if count == 0 {
        tr("common", "pr_review_no_approvals").to_owned()
    } else {
        tf("common", "pr_review_approvals", &[("count", &count)])
    }
}

/// The two lines of the Review column.
fn review_lines(review: &ReviewSummary) -> (&'static str, Option<String>) {
    let t = |key| tr("common", key);
    match review {
        ReviewSummary::Draft => (t("pr_row_draft"), Some(t("pr_review_not_ready").into())),
        ReviewSummary::YourReview { approvals: n } => (t("pr_review_yours"), Some(approvals(*n))),
        ReviewSummary::ChangesRequested { by, by_you, at } => {
            let name = if *by_you {
                Some(t("pr_you"))
            } else {
                by.as_deref()
            };
            let age = at
                .as_deref()
                .map(|at| format_age(at, chrono::Utc::now()))
                .unwrap_or_default();
            let sub = name.map(|name| {
                if age.is_empty() {
                    tf("common", "pr_review_by", &[("name", &name)])
                } else {
                    tf(
                        "common",
                        "pr_review_by_age",
                        &[("name", &name), ("age", &age)],
                    )
                }
            });
            (t("pr_review_changes"), sub)
        }
        ReviewSummary::Approved { approvals: n } => {
            (t("pr_review_approved"), (*n > 0).then(|| approvals(*n)))
        }
        ReviewSummary::Waiting { from } => (
            t("pr_review_waiting"),
            Some(tf("common", "pr_review_from", &[("names", &names(from))])),
        ),
        ReviewSummary::ReviewRequired {
            approvals: n,
            commenters,
        } => {
            let sub = if *n > 0 {
                approvals(*n)
            } else if !commenters.is_empty() {
                tf(
                    "common",
                    "pr_review_commented_by",
                    &[("names", &names(commenters))],
                )
            } else {
                t("pr_review_nobody").to_owned()
            };
            (t("pr_review_required"), Some(sub))
        }
        ReviewSummary::Commented { commenters } => (
            t("pr_review_commented"),
            Some(tf(
                "common",
                "pr_review_by",
                &[("name", &names(commenters))],
            )),
        ),
        ReviewSummary::None => (t("pr_review_none"), Some(t("pr_review_nobody").into())),
        ReviewSummary::YouReviewer => (t("pr_review_you_reviewer"), None),
        ReviewSummary::Reviewers { from } => (t("pr_review_has_reviewers"), Some(names(from))),
    }
}

fn person_label(person: &Person) -> String {
    let key = match person.state {
        PersonState::Author => "pr_person_author",
        PersonState::Assigned => "pr_person_assigned",
        PersonState::Reviewer => "pr_person_reviewer",
        PersonState::Requested => "pr_person_requested",
        PersonState::Approved => "pr_person_approved",
        PersonState::ChangesRequested => "pr_person_changes_requested",
        PersonState::Commented => "pr_person_commented",
        PersonState::Dismissed => "pr_person_dismissed",
        PersonState::Reviewed => "pr_person_reviewed",
    };
    let name = if person.is_you {
        tr("common", "pr_you")
    } else {
        person.name.as_str()
    };
    tf("common", key, &[("name", &name)])
}

fn initials(person: &Person) -> String {
    if person.is_you {
        tr("common", "pr_you").to_owned()
    } else {
        person
            .name
            .chars()
            .take(2)
            .collect::<String>()
            .to_uppercase()
    }
}

fn avatar_width(ui: &Ui, person: &Person) -> f32 {
    if person.is_you {
        (text_width(
            ui,
            &initials(person),
            sans(Type::Micro.size(), Weight::SemiBold),
        ) + 8.0)
            .max(AVATAR)
    } else {
        AVATAR
    }
}

fn people_width(ui: &Ui, pr: &PullRequest, user: Option<&str>) -> f32 {
    let (author, others) = pulls::people(pr, user);
    let mut width: f32 = 0.0;
    let mut add = |w: f32| {
        width += if width > 0.0 { w + 8.0 } else { w };
    };
    if let Some(author) = &author {
        add(avatar_width(ui, author));
        if !others.is_empty() {
            add(1.0);
        }
    }
    for person in others.iter().take(SHOWN) {
        add(avatar_width(ui, person));
    }
    if others.len() > SHOWN {
        add(text_width(
            ui,
            &format!("+{}", others.len() - SHOWN),
            mono(Type::Meta.size(), Weight::Regular),
        ));
    }
    width + 6.0
}

pub(super) fn natural_widths(
    ui: &Ui,
    rows: &[&PullRequest],
    user: Option<&str>,
    in_review: &HashSet<u64>,
) -> [f32; 4] {
    let head = |key| text_width(ui, tr("common", key), Type::Caption.font());
    let mut people = head("pr_col_people");
    let mut review = head("pr_col_review");
    let mut updated = head("pr_col_updated");
    let now = chrono::Utc::now();
    // The longest single word: as narrow as the review column wraps.
    let mut word = review;
    let widest = |text: &str, font: egui::FontId| {
        text.split_whitespace()
            .map(|w| text_width(ui, w, font.clone()))
            .fold(0.0, f32::max)
    };
    for pr in rows {
        people = people.max(people_width(ui, pr, user));
        if let Some(summary) = pulls::review_summary(pr, user, in_review.contains(&pr.number)) {
            let (title, sub) = review_lines(&summary);
            review = review.max(text_width(ui, title, Type::Body.font()));
            word = word.max(widest(title, Type::Body.font()));
            if let Some(sub) = sub {
                word = word.max(widest(&sub, Type::Caption.font()));
                review = review.max(text_width(ui, &sub, Type::Caption.font()).min(220.0));
            }
        }
        if let Some(at) = &pr.updated_at {
            updated = updated.max(text_width(
                ui,
                &crate::scm_state::time_ago(at, now),
                mono(Type::Meta.size(), Weight::Regular),
            ));
        }
    }
    [
        people + 2.0 * PAD_X,
        review + 2.0 * PAD_X,
        updated + 2.0 * PAD_X,
        word + 2.0 * PAD_X,
    ]
}

/// The scroll offset after this frame's wheel, keys and scrollbar.
fn scroll(ui: &mut Ui, t: &ThemeTokens, offset: &mut f32, area: Rect, content: f32) {
    let view = area.width() - PIN;
    let max = (content - view).max(0.0);
    let id = Id::unique("pr-table-region");
    // Focusable, so the keyboard can scroll it at narrow widths.
    let region = ui.interact(
        area,
        id,
        if max > 0.0 {
            Sense::focusable_noninteractive()
        } else {
            Sense::hover()
        },
    );
    region.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, true, tr("common", "pr_table_label"))
    });
    if max > 0.0 {
        if ui.rect_contains_pointer(area) {
            let dx = ui.input_mut(|i| {
                let dx = i.smooth_scroll_delta.x;
                i.smooth_scroll_delta.x = 0.0;
                dx
            });
            *offset -= dx;
        }
        if region.has_focus() {
            paint_focus_ring(ui.painter(), area, 0.0, t);
            ui.input_mut(|i| {
                if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    *offset += 40.0;
                }
                if i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    *offset -= 40.0;
                }
            });
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    id,
                    egui::EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        let track = Rect::from_min_max(
            pos2(area.left(), area.bottom() - 6.0),
            pos2(area.left() + view, area.bottom()),
        );
        let thumb_w = (view * view / content).max(24.0);
        let thumb = Rect::from_min_size(
            pos2(track.left() + (view - thumb_w) * *offset / max, track.top()),
            vec2(thumb_w, 5.0),
        );
        let bar = ui.interact(track, id.with("bar"), Sense::drag());
        if bar.dragged() {
            *offset += bar.drag_delta().x * max / (view - thumb_w).max(1.0);
        }
        let color = if bar.hovered() || bar.dragged() {
            t.c.text_dim
        } else {
            t.c.divider
        };
        ui.painter().rect_filled(thumb, radius(3.0), color);
    }
    *offset = offset.clamp(0.0, max);
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    prs: &[PullRequest],
    view: &View,
) {
    let width = ui.available_width();
    let cols = Columns::fit(width, view.natural);
    let user = view.user.as_deref();
    // Once for all the rows on screen.
    let links = super::slot::links(s, repo);
    let overflow = cols.total() > width - PIN + 0.5;
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    // Last frame's height, for the scroll region and its bar.
    let height_id = ui.scope_id().with(("pr-table-height", repo));
    let last: f32 = ui.data(|d| d.get_temp(height_id)).unwrap_or(HEAD);
    let area = Rect::from_min_size(pos2(left, top), vec2(width, last));
    let mut offset = s.project_page.scroll_x;
    let x0 = left - offset.min((cols.total() - (width - PIN)).max(0.0));
    let clip_left = |ui: &Ui, rect: Rect| {
        ui.clip_rect().intersect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2(left + width - PIN, rect.bottom()),
        ))
    };

    // Header.
    let (head, _) = ui.allocate_exact_size(vec2(width, HEAD), Sense::hover());
    let painter = ui.painter().with_clip_rect(clip_left(ui, head));
    let mut x = x0;
    for (key, w, pad) in [
        ("pr_col_title", cols.title, 16.0),
        ("pr_col_people", cols.people, PAD_X),
        ("pr_col_review", cols.review, PAD_X),
        ("pr_col_updated", cols.updated, PAD_X),
    ] {
        column_header(
            ui,
            key,
            Rect::from_min_size(pos2(x, head.top()), vec2(w, HEAD)),
        );
        painter.text(
            pos2(x + pad, head.center().y),
            egui::Align2::LEFT_CENTER,
            tr("common", key),
            Type::Caption.font(),
            t.c.text_muted,
        );
        x += w;
    }
    let pinned = Rect::from_min_max(pos2(head.right() - PIN, head.top()), head.max);
    column_header(ui, "pr_col_workspace", pinned);
    ui.painter().text(
        pos2(head.right() - PIN + PAD_X, head.center().y),
        egui::Align2::LEFT_CENTER,
        tr("common", "pr_col_workspace"),
        Type::Caption.font(),
        t.c.text_muted,
    );
    ui.painter().hline(
        head.x_range(),
        head.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );

    let near = near_the_screen(ui, s, view, prs);
    let panel = s.project_page.options.as_ref().map(|o| o.number);
    for (i, &at) in view.visible.iter().enumerate() {
        let pr = &prs[at];
        // The rows either side of those on screen are drawn too, however tall,
        // and both ends, for a table that is out of sight altogether: Tab can
        // only reach a control that exists. So is the row whose options are
        // open, which would lose what was typed with it.
        let draw = near[i.saturating_sub(1)..(i + 2).min(near.len())].contains(&true)
            || i == 0
            || i + 1 == near.len()
            || panel == Some(pr.number);
        row(
            ui,
            s,
            t,
            repo,
            pr,
            user,
            view.in_review.contains(&pr.number),
            &links,
            cols,
            x0,
            i + 1 == view.visible.len(),
            draw,
        );
    }
    if overflow {
        ui.allocate_exact_size(vec2(width, 7.0), Sense::hover());
    }
    let height = ui.cursor().top() - top;
    if (height - last).abs() > 0.5 {
        ui.data_mut(|d| d.insert_temp(height_id, height));
        ui.ctx().request_repaint();
    }
    // The pinned column's left edge.
    ui.painter().vline(
        left + width - PIN + 0.5,
        egui::Rangef::new(top, top + height),
        Stroke::new(1.0, t.c.border_subtle),
    );
    scroll(ui, t, &mut offset, area, cols.total());
    s.project_page.scroll_x = offset;
}

#[allow(clippy::too_many_arguments)]
fn row(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    pr: &PullRequest,
    user: Option<&str>,
    in_review: bool,
    links: &Links,
    cols: Columns,
    x0: f32,
    last: bool,
    draw: bool,
) {
    let width = ui.available_width();
    let cached = s.project_page.heights.get(&pr.number).copied();
    let height = row_height(cached.as_ref());
    let top = ui.cursor().top();
    let left = ui.cursor().left();
    let rect = Rect::from_min_size(pos2(left, top), vec2(width, height));
    // Rows off screen keep the height they had.
    if cached.is_some() && !draw {
        // In place of the row's child: egui counts ids, and if they moved with
        // what is drawn, the focused control would be lost.
        ui.skip_ahead_auto_ids(1);
        ui.advance_cursor_after_rect(rect);
        return;
    }
    // The row's own node, which its cells hang from.
    let mut line = ui.new_child(UiBuilder::new().id_salt(("row", pr.number)).max_rect(rect));
    line.ctx()
        .accesskit_node_builder(line.unique_id(), |node| node.set_role(egui::Role::Row));
    let id = ui.scope_id().with(("pr-row", pr.number));
    // Under the row's controls, so theirs win.
    // Not a Tab stop: there is nothing to press.
    let response = ui.interact(rect, id, Sense::CLICK);
    // The title link and the buttons take the clicks over them.
    crate::ui::menu::container(&response, t, |ui| {
        crate::views::scm_view::pr_menu(ui, s, repo, pr)
    });
    let hovered = ui.rect_contains_pointer(rect);
    if hovered {
        ui.painter().rect_filled(rect, 0.0, t.c.hover_bg_subtle);
    }
    let previous = cached.unwrap_or([0.0; 5]);
    let inner = height - 2.0 * PAD_Y;
    let view = Rect::from_min_max(pos2(left, top), pos2(left + width - PIN, top + height));
    let mut heights = [0.0f32; 5];
    let mut x = x0;
    let widths = [cols.title, cols.people, cols.review, cols.updated];
    for (column, w) in widths.into_iter().enumerate() {
        let pad = if column == 0 { 16.0 } else { PAD_X };
        // Centred by what it measured last time.
        let shift = ((inner - previous[column]) / 2.0).max(0.0);
        let cell = Rect::from_min_size(
            pos2(x + pad, top + PAD_Y + shift),
            vec2((w - pad - PAD_X).max(1.0), inner),
        );
        x += w;
        if !cell.intersects(view) {
            heights[column] = previous[column];
            line.skip_ahead_auto_ids(1);
            continue;
        }
        let mut child = line.new_child(
            UiBuilder::new()
                .id_salt((pr.number, column))
                .max_rect(cell)
                .layout(Layout::top_down(Align::Min)),
        );
        cell_role(&child);
        child.shrink_clip_rect(view);
        child.spacing_mut().item_spacing = vec2(8.0, 4.0);
        match column {
            0 => title_cell(&mut child, s, t, pr),
            1 => people_cell(&mut child, t, pr, user),
            2 => review_cell(&mut child, t, pr, user, in_review),
            _ => updated_cell(&mut child, t, pr),
        }
        heights[column] = child.min_rect().height();
    }
    // The pinned cell covers whatever scrolled under it.
    let pin = Rect::from_min_max(
        pos2(left + width - PIN, top),
        pos2(left + width, top + height),
    );
    ui.painter().rect_filled(pin, 0.0, t.c.surface_raised);
    if hovered {
        ui.painter().rect_filled(pin, 0.0, t.c.hover_bg_subtle);
    }
    let shift = ((inner - previous[4]) / 2.0).max(0.0);
    let cell = Rect::from_min_max(
        pos2(pin.left() + PAD_X, top + PAD_Y + shift),
        pos2(pin.right() - 16.0, top + PAD_Y + inner.max(previous[4])),
    );
    let mut child = line.new_child(
        UiBuilder::new()
            .id_salt((pr.number, 4usize))
            .max_rect(cell)
            .layout(Layout::top_down(Align::Min)),
    );
    cell_role(&child);
    child.spacing_mut().item_spacing = vec2(8.0, 4.0);
    super::slot::show(&mut child, s, t, repo, pr, user, links);
    heights[4] = child.min_rect().height();
    // Not allocated as a widget: one that sensed clicks over the whole row
    // would take its controls' clicks.
    ui.advance_cursor_after_rect(rect);
    if !last {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom() - 0.5,
            Stroke::new(1.0, t.c.border_subtle),
        );
    }
    if cached != Some(heights) {
        s.project_page.heights.insert(pr.number, heights);
        ui.ctx().request_repaint();
    }
}

fn row_height(cached: Option<&[f32; 5]>) -> f32 {
    cached.map_or(70.0, |h| {
        h.iter().copied().fold(20.0, f32::max) + 2.0 * PAD_Y
    })
}

/// Which rows are on screen or just past its edge, by the heights they had.
fn near_the_screen(ui: &Ui, s: &AppState, view: &View, prs: &[PullRequest]) -> Vec<bool> {
    let mut top = ui.cursor().top();
    let x = ui.cursor().x_range();
    view.visible
        .iter()
        .map(|&at| {
            let height = row_height(s.project_page.heights.get(&prs[at].number));
            let rect = Rect::from_x_y_ranges(x, top..=top + height);
            top += height + ui.spacing().item_spacing.y;
            ui.is_rect_visible(rect.expand2(vec2(0.0, REACH)))
        })
        .collect()
}

fn column_header(ui: &Ui, key: &'static str, rect: Rect) {
    let response = ui.interact(rect, ui.scope_id().with(key), Sense::hover());
    let name = tr("common", key);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
    ui.ctx().accesskit_node_builder(response.id, |node| {
        node.set_role(egui::Role::ColumnHeader);
    });
}

fn cell_role(ui: &Ui) {
    ui.ctx()
        .accesskit_node_builder(ui.unique_id(), |node| node.set_role(egui::Role::Cell));
}

fn state_look(t: &ThemeTokens, pr: &PullRequest) -> (&'static str, Color32, &'static str) {
    match pr.state {
        PrState::Open => ("pull-request", t.c.badge_done, "pr_row_open"),
        PrState::Draft => ("pr-draft", t.c.text_muted, "pr_row_draft"),
        PrState::Merged => ("merge", t.c.badge_plan, "pr_row_merged"),
        PrState::Closed => ("pr-closed", t.c.status_stopped, "pr_row_closed"),
    }
}

fn line(ui: &mut Ui, text: &str, font: egui::FontId, color: Color32) -> egui::Response {
    ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap())
}

fn title_cell(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, pr: &PullRequest) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (glyph, color, label) = state_look(t, pr);
        let (rect, response) = ui.allocate_exact_size(vec2(14.0, 20.0), Sense::hover());
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 10.0), Vec2::splat(14.0)),
            glyph,
            color,
        );
        let label = tr("common", label);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
        response.on_hover_text(label);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            let branches = format!("{} ← {}", pr.base, pr.branch);
            let width = ui.available_width();
            let mut galley = ui.painter().layout(
                pr.title.clone(),
                Type::BodyStrong.font(),
                t.c.text_primary,
                width,
            );
            if is_web_url(&pr.url) {
                let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
                response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Link, true, &pr.title));
                if response.hovered() {
                    let mut job = (*galley.job).clone();
                    for section in &mut job.sections {
                        section.format.underline = Stroke::new(1.0, t.c.text_primary);
                    }
                    galley = ui.fonts_mut(|f| f.layout_job(job));
                }
                ui.painter().galley(rect.min, galley, t.c.text_primary);
                if response.has_focus() {
                    paint_focus_ring(ui.painter(), rect.expand(2.0), 3.0, t);
                }
                if response.gained_focus() {
                    response.scroll_to_me(None);
                }
                if response
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(&branches)
                    .clicked()
                {
                    s.act(Action::OpenUrl(pr.url.clone()));
                }
            } else {
                let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
                response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &pr.title));
                ui.painter().galley(rect.min, galley, t.c.text_primary);
                response.on_hover_text(&branches);
            }
            meta_line(ui, t, pr);
        });
    });
}

fn meta_line(ui: &mut Ui, t: &ThemeTokens, pr: &PullRequest) {
    let meta = mono(Type::Meta.size(), Weight::Regular);
    let caption = Type::Caption.font();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        ui.spacing_mut().interact_size.y = 18.0;
        let number = format!("#{}", pr.number);
        ui.label(
            egui::RichText::new(number)
                .font(meta.clone())
                .color(t.c.text_muted),
        );
        if pr.additions.is_some() || pr.deletions.is_some() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let added = format_churn(pr.additions.unwrap_or(0) as f64, true);
                let removed = format_churn(pr.deletions.unwrap_or(0) as f64, false);
                ui.label(
                    egui::RichText::new(added)
                        .font(meta.clone())
                        .color(t.c.diff_added_text),
                );
                ui.label(
                    egui::RichText::new(removed)
                        .font(meta.clone())
                        .color(t.c.diff_removed_text),
                );
            });
        }
        if let Some(checks) = checks_summary(pr) {
            let (glyph, color, text) = match checks {
                Checks::Failing(None) => (
                    "close",
                    t.c.status_stopped,
                    tr("common", "pr_checks_failing").to_owned(),
                ),
                Checks::Failing(Some(n)) => (
                    "close",
                    t.c.status_stopped,
                    tf("common", "pr_checks_failing_count", &[("count", &n)]),
                ),
                Checks::Success => (
                    "check",
                    t.c.badge_done,
                    tr("common", "pr_checks_pass").to_owned(),
                ),
                Checks::Pending => (
                    "ci-running",
                    t.c.accent_warning,
                    tr("common", "pr_checks_running").to_owned(),
                ),
            };
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
                icons::paint(ui.painter(), rect, glyph, color);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(text)
                            .font(caption.clone())
                            .color(t.c.text_muted),
                    )
                    .extend(),
                );
            });
        }
        if pr.is_fork == Some(true) {
            chip(ui, t, tr("common", "pr_from_fork"), None, false);
        }
        for label in &pr.labels {
            let color =
                pulls::label_color(&label.color).map(|[r, g, b]| Color32::from_rgb(r, g, b));
            chip(ui, t, &label.name, color, true);
        }
    });
}

/// The fork tag (bordered) or a label (a pill with its provider's colour,
/// which is content, not a theme colour).
fn chip(ui: &mut Ui, t: &ThemeTokens, text: &str, swatch: Option<Color32>, pill: bool) {
    let lead = if swatch.is_some() { 12.0 } else { 0.0 };
    let pad = if pill { 7.0 } else { 6.0 };
    let galley = truncated(
        ui,
        text,
        Type::Micro.font(),
        t.c.text_muted,
        180.0 - 2.0 * pad - lead,
    );
    let size = vec2(galley.size().x + 2.0 * pad + lead, 18.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    if pill {
        ui.painter().rect_filled(rect, radius(9.0), t.c.hover_bg);
    } else {
        ui.painter().rect_stroke(
            rect,
            radius(t.radii.sm),
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Inside,
        );
    }
    if let Some(color) = swatch {
        let dot = Rect::from_center_size(
            pos2(rect.left() + pad + 3.5, rect.center().y),
            Vec2::splat(7.0),
        );
        // The ring keeps a swatch that matches the chip visible.
        ui.painter().rect(
            dot,
            radius(2.0),
            color,
            Stroke::new(1.0, t.c.divider),
            StrokeKind::Outside,
        );
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    let elided = galley.elided;
    ui.painter().galley(
        pos2(
            rect.left() + pad + lead,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        t.c.text_muted,
    );
    if elided {
        response.on_hover_text(text);
    }
}

fn avatar(ui: &mut Ui, t: &ThemeTokens, person: &Person) {
    let width = avatar_width(ui, person);
    let (rect, response) = ui.allocate_exact_size(vec2(width, AVATAR), Sense::hover());
    let (fill, border, ink) = if person.is_you {
        (t.c.text_primary, t.c.text_primary, t.c.app_bg)
    } else {
        (t.c.hover_bg, t.c.divider, t.c.text_primary)
    };
    ui.painter().rect(
        rect,
        radius(AVATAR / 2.0),
        fill,
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        initials(person),
        sans(Type::Micro.size(), Weight::SemiBold),
        ink,
    );
    let badge = match person.state {
        PersonState::Approved => Some(("check", t.c.badge_done)),
        PersonState::ChangesRequested => Some(("close", t.c.status_stopped)),
        PersonState::Requested => Some(("clock", t.c.accent_warning)),
        PersonState::Commented => Some(("chat", t.c.text_muted)),
        _ => None,
    };
    if let Some((glyph, color)) = badge {
        let at = Rect::from_min_size(rect.right_bottom() - vec2(6.0, 6.0), Vec2::splat(12.0));
        ui.painter().circle_filled(at.center(), 6.0, t.c.app_bg);
        icons::paint(ui.painter(), at, glyph, color);
    }
    let label = person_label(person);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
    response.on_hover_text(label);
}

fn people_cell(ui: &mut Ui, t: &ThemeTokens, pr: &PullRequest, user: Option<&str>) {
    let (author, others) = pulls::people(pr, user);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(author) = &author {
            avatar(ui, t, author);
            if !others.is_empty() {
                let (rect, _) = ui.allocate_exact_size(vec2(1.0, 16.0), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, t.c.divider);
            }
        }
        for person in others.iter().take(SHOWN) {
            avatar(ui, t, person);
        }
        if let Some(hidden) = others.get(SHOWN..).filter(|h| !h.is_empty()) {
            let all = hidden
                .iter()
                .map(person_label)
                .collect::<Vec<_>>()
                .join("; ");
            let response = ui.add(
                egui::Label::new(
                    egui::RichText::new(format!("+{}", hidden.len()))
                        .font(mono(Type::Meta.size(), Weight::Regular))
                        .color(t.c.text_muted),
                )
                .extend()
                .sense(Sense::hover()),
            );
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &all));
            response.on_hover_text(all);
        }
    });
}

fn review_cell(
    ui: &mut Ui,
    t: &ThemeTokens,
    pr: &PullRequest,
    user: Option<&str>,
    in_review: bool,
) {
    let Some(summary) = pulls::review_summary(pr, user, in_review) else {
        return;
    };
    ui.spacing_mut().item_spacing.y = 0.0;
    let (title, sub) = review_lines(&summary);
    line(ui, title, Type::Body.font(), t.c.text_primary);
    if let Some(sub) = sub {
        line(ui, &sub, Type::Caption.font(), t.c.text_muted);
    }
}

fn updated_cell(ui: &mut Ui, t: &ThemeTokens, pr: &PullRequest) {
    let age = pr
        .updated_at
        .as_deref()
        .map(|at| crate::scm_state::time_ago(at, chrono::Utc::now()))
        .unwrap_or_default();
    ui.add(
        egui::Label::new(
            egui::RichText::new(age)
                .font(mono(Type::Meta.size(), Weight::Regular))
                .color(t.c.text_muted),
        )
        .extend(),
    );
}

#[cfg(test)]
mod tests {
    use super::Columns;

    #[test]
    fn the_review_column_wraps_and_the_title_keeps_its_share() {
        // The old page at 1440: title 46%, the review column as narrow as
        // "requested".
        let cols = Columns::fit(1130.0, [213.0, 140.0, 73.0, 86.0]);
        assert!((cols.title - 1130.0 * 0.46).abs() < 3.0, "{}", cols.title);
        assert!((cols.review - 86.0).abs() < 3.0, "{}", cols.review);
        assert_eq!(cols.people, 213.0);
    }
}
