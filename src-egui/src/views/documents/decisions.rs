//! The Decisions view: every `cd-decision` block of
//! every document's current version, newest first, filterable by status and
//! by the current repository. A row opens its document. Its right-click menu
//! quotes the decision into the chat or accepts the document (current version
//! only), and hovering it shows what was rejected and when to revisit.

use egui::{Color32, CursorIcon, Frame, Margin, Rect, ScrollArea, Sense, Stroke, pos2, vec2};

use claudette::model::{DocumentDecision, DocumentStatus};

use crate::documents_state::{DocsAction, current_repo};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{label, text};
use crate::views::Cx;

use super::model::{self, status_label};
use super::widgets::{filter_chip, status_chip};
use chrono::Datelike;

fn act(s: &mut AppState, a: DocsAction) {
    s.act(Action::Documents(a));
}

/// The table's columns as shares of its width (`table-layout: fixed`).
const SHARES: [f32; 6] = [0.36, 0.13, 0.20, 0.11, 0.08, 0.12];
/// Narrower than this each row stacks, one labelled line per column.
const STACK_BELOW: f32 = 720.0;

fn headings() -> [&'static str; 6] {
    [
        "decisions.col_decision",
        "decisions.col_status",
        "decisions.col_document",
        "decisions.col_written_by",
        "decisions.col_date",
        "decisions.col_superseded_by",
    ]
    .map(|key| crate::i18n::t("documents", key))
}

/// "Dec 9", with the year when it is not this year.
fn decision_date(ts: &str) -> String {
    let Some(at) = model::parse_ts(ts) else {
        return String::new();
    };
    let at = at.with_timezone(&chrono::Local);
    let format = if at.year() == chrono::Local::now().year() {
        "%b %-d"
    } else {
        "%b %-d, %Y"
    };
    at.format(format).to_string()
}

pub fn show(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    // The page header (title and tabs) ends 16px under the tabs.
    ui.add_space(16.0);
    crate::ui::primitives::divider(ui, t.c.border_subtle);
    ScrollArea::vertical()
        .id_salt("documents-decisions")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin {
                    left: 24,
                    right: 24,
                    top: 20,
                    bottom: 32,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    toolbar(ui, s, t);
                    ui.add_space(12.0);
                    let data = s.documents.decisions.data.clone();
                    if let Some(e) = &s.documents.decisions.error {
                        let msg = if data.is_some() {
                            crate::i18n::t("documents", "decisions.stale").to_string()
                        } else {
                            crate::i18n::tf(
                                "documents",
                                "decisions.load_failed",
                                &[("message", &(e))],
                            )
                        };
                        label(ui, text(msg, Type::Body, t.c.accent_error));
                        ui.add_space(12.0);
                    }
                    let Some(d) = data else {
                        if s.documents.decisions.loading {
                            crate::ui::primitives::loading_label(
                                ui,
                                t,
                                "Loading decisions",
                                std::time::Instant::now(),
                            );
                        }
                        return;
                    };
                    for w in &d.warnings {
                        label(ui, text(w, Type::Caption, t.c.accent_warning));
                        ui.add_space(8.0);
                    }
                    if d.decisions.is_empty() {
                        empty(ui, s, t);
                        return;
                    }
                    if d.decisions.len() as u32 >= crate::backend::documents::DECISIONS_LIMIT {
                        label(
                            ui,
                            text(
                                crate::i18n::tf(
                                    "documents",
                                    "decisions.showing_first",
                                    &[("count", &(d.decisions.len()))],
                                ),
                                Type::Caption,
                                t.c.text_dim,
                            ),
                        );
                        ui.add_space(8.0);
                    }
                    table(ui, s, t, &d.decisions);
                });
        });
}

fn toolbar(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
        ui.spacing_mut().interact_size.y = 24.0;
        let statuses: Vec<Option<DocumentStatus>> = [None]
            .into_iter()
            .chain(DocumentStatus::ALL.map(Some))
            .collect();
        let names: Vec<String> = statuses
            .iter()
            .map(|st| {
                st.map_or(
                    crate::i18n::t("documents", "decisions.all_statuses"),
                    status_label,
                )
                .to_owned()
            })
            .collect();
        let current = statuses
            .iter()
            .position(|st| *st == s.documents.decision_status)
            .unwrap_or(0);
        if let Some(i) = super::filters::select(
            ui,
            t,
            "decision-status",
            crate::i18n::t("documents", "decisions.filter_status"),
            current,
            &names,
        ) {
            act(s, DocsAction::SetDecisionStatus(statuses[i]));
        }
        let has_repo = current_repo(s).is_some();
        let on = s.documents.decisions_this_repo;
        ui.scope(|ui| {
            if !has_repo && !on {
                ui.disable();
            }
            let resp = filter_chip(
                ui,
                t,
                crate::i18n::t("documents", "decisions.this_repo"),
                None,
                None,
                on,
            );
            let resp = if has_repo {
                resp
            } else {
                resp.on_disabled_hover_text(crate::i18n::t("documents", "decisions.no_repo"))
            };
            if resp.clicked() {
                act(s, DocsAction::ToggleDecisionsThisRepo);
            }
        });
    });
}

fn empty(ui: &mut egui::Ui, s: &AppState, t: &ThemeTokens) {
    let filtered = s.documents.decision_status.is_some() || s.documents.decisions_this_repo;
    ui.add_space(48.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let (title, body) = if filtered {
            (
                crate::i18n::t("documents", "decisions.no_results_title"),
                crate::i18n::t("documents", "decisions.no_results_body"),
            )
        } else {
            (
                crate::i18n::t("documents", "decisions.empty_title"),
                crate::i18n::t("documents", "decisions.empty_body"),
            )
        };
        label(ui, text(title, Type::Title, t.c.text_primary));
        ui.set_max_width(420.0);
        label(ui, text(body, Type::Body, t.c.text_muted));
    });
}

fn table(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens, rows: &[DocumentDecision]) {
    let width = ui.available_width();
    if width <= STACK_BELOW {
        for d in rows {
            stacked(ui, s, t, d, width);
        }
        return;
    }
    let widths = SHARES.map(|share| share * width);
    let (head, _) = ui.allocate_exact_size(vec2(width, 37.0), Sense::hover());
    let mut x = head.left();
    for (name, w) in headings().into_iter().zip(widths) {
        ui.painter().text(
            pos2(x + 12.0, head.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            sans(Type::Caption.size(), Weight::Medium),
            t.c.text_dim,
        );
        x += w;
    }
    rule(ui, t, head);
    for d in rows {
        row(ui, s, t, d, widths);
    }
}

fn rule(ui: &egui::Ui, t: &ThemeTokens, rect: Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );
}

/// Text wrapped to `width`, anywhere if a word is longer than the cell.
fn wrapped(
    ui: &egui::Ui,
    text: &str,
    font: egui::FontId,
    line_height: f32,
    color: Color32,
    width: f32,
    max_rows: usize,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple(text.to_owned(), font, color, width.max(1.0));
    job.sections[0].format.line_height = Some(line_height);
    job.wrap.max_rows = max_rows;
    job.wrap.overflow_character = Some('…');
    ui.fonts_mut(|f| f.layout_job(job))
}

/// The cells of one row, laid out to their widths.
struct Cells {
    decided: std::sync::Arc<egui::Galley>,
    because: std::sync::Arc<egui::Galley>,
    document: std::sync::Arc<egui::Galley>,
    author: std::sync::Arc<egui::Galley>,
    date: std::sync::Arc<egui::Galley>,
    by: std::sync::Arc<egui::Galley>,
}

impl Cells {
    fn new(ui: &egui::Ui, t: &ThemeTokens, d: &DocumentDecision, widths: [f32; 6]) -> Self {
        let superseded = model::decision_superseded(d);
        let dimmed = |color: Color32| if superseded { t.c.text_dim } else { color };
        let body = |text: &str, color, width| {
            wrapped(
                ui,
                text,
                Type::Body.font(),
                Type::Body.line_height(),
                color,
                width,
                usize::MAX,
            )
        };
        let author = d
            .written_by
            .as_deref()
            .map_or_else(|| "—".to_owned(), model::harness_label);
        let by = d.superseded_by.as_ref();
        Self {
            decided: body(&d.decided, dimmed(t.c.text_primary), widths[0]),
            because: wrapped(
                ui,
                &d.because,
                Type::Caption.font(),
                Type::Caption.line_height(),
                t.c.text_dim,
                widths[0],
                2,
            ),
            document: body(&d.document.title, dimmed(t.c.text_muted), widths[2]),
            author: body(&author, dimmed(t.c.text_muted), widths[3]),
            date: wrapped(
                ui,
                &decision_date(&d.written_at),
                mono(Type::Caption.size(), Weight::Regular),
                Type::Body.line_height(),
                dimmed(t.c.text_muted),
                widths[4],
                usize::MAX,
            ),
            by: match by {
                Some(by) => body(&by.title, t.c.text_muted, widths[5]),
                None => body("—", t.c.text_faint, widths[5]),
            },
        }
    }

    fn height(&self) -> f32 {
        let decision = self.decided.size().y + 4.0 + self.because.size().y;
        [&self.document, &self.author, &self.by]
            .iter()
            .fold(decision.max(20.0), |h, g| h.max(g.size().y))
    }
}

/// A title that opens a document: underlined while hovered.
fn link(
    ui: &mut egui::Ui,
    galley: std::sync::Arc<egui::Galley>,
    at: egui::Pos2,
    id: egui::Id,
) -> egui::Response {
    let rect = Rect::from_min_size(at, galley.size());
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let color = galley.job.sections[0].format.color;
    ui.painter().galley(at, galley.clone(), color);
    if resp.hovered() || resp.has_focus() {
        for row in &galley.rows {
            let line = row.rect().translate(at.to_vec2());
            ui.painter()
                .hline(line.x_range(), line.bottom() - 3.0, Stroke::new(1.0, color));
        }
    }
    resp
}

fn open(s: &mut AppState, id: &str) {
    act(
        s,
        DocsAction::Open {
            id: id.to_owned(),
            number: None,
            prefer_pane: false,
        },
    );
}

/// The hover text and right-click menu of one row.
fn row_actions(resp: egui::Response, s: &mut AppState, d: &DocumentDecision) {
    let mut more = Vec::new();
    if !d.rejected.is_empty() {
        more.push(format!("Rejected: {}", d.rejected.join("; ")));
    }
    if let Some(reason) = &d.revisit_if {
        more.push(format!("Revisit if {reason}"));
    }
    let resp = if more.is_empty() {
        resp
    } else {
        resp.on_hover_text(more.join("\n"))
    };
    resp.context_menu(|ui| {
        if ui
            .button(crate::i18n::t("documents", "chat.open"))
            .clicked()
        {
            open(s, &d.document.id);
            ui.close();
        }
        if ui
            .button(crate::i18n::t("documents", "ask.ask_about_this"))
            .clicked()
        {
            act(
                s,
                DocsAction::AskAbout {
                    doc_id: d.document.id.clone(),
                    title: d.document.title.clone(),
                    version: d.version,
                    quote: Some(format!("Decided: {}\nBecause: {}", d.decided, d.because)),
                },
            );
            ui.close();
        }
        if matches!(d.status, DocumentStatus::Draft | DocumentStatus::InReview)
            && ui
                .button(crate::i18n::t("documents", "lifecycle.accept"))
                .clicked()
        {
            // The decision's version is its document's current one.
            act(
                s,
                DocsAction::SetStatus {
                    id: d.document.id.clone(),
                    status: DocumentStatus::Accepted,
                    expected_version: d.version,
                },
            );
            ui.close();
        }
    });
}

fn row(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    d: &DocumentDecision,
    widths: [f32; 6],
) {
    let cells = Cells::new(ui, t, d, widths.map(|w| w - 24.0));
    let width = widths.iter().sum();
    let (rect, resp) = ui.allocate_exact_size(vec2(width, cells.height() + 17.0), Sense::click());
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, t.c.hover_bg_subtle);
    }
    rule(ui, t, rect);
    let id = resp.id;
    let top = rect.top() + 8.0;
    let mut x = rect.left() + 12.0;
    let mut opened = None;
    let under = top + cells.decided.size().y + 4.0;
    if link(ui, cells.decided, pos2(x, top), id.with("decided")).clicked() {
        opened = Some(d.document.id.clone());
    }
    ui.painter()
        .galley(pos2(x, under), cells.because, t.c.text_dim);
    x += widths[0];
    let mut chip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(pos2(x, top), vec2(widths[1], 20.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    status_chip(&mut chip, t, d.status);
    x += widths[1];
    for (galley, w) in [
        (cells.document, widths[2]),
        (cells.author, widths[3]),
        (cells.date, widths[4]),
    ] {
        ui.painter().galley(pos2(x, top), galley, t.c.text_muted);
        x += w;
    }
    match &d.superseded_by {
        Some(by) => {
            let resp =
                link(ui, cells.by, pos2(x, top), id.with("by")).on_hover_text(crate::i18n::tf(
                    "documents",
                    "decisions.open_superseding",
                    &[("title", &(by.title))],
                ));
            if resp.clicked() {
                opened = Some(by.id.clone());
            }
        }
        None => {
            ui.painter().galley(pos2(x, top), cells.by, t.c.text_faint);
        }
    }
    if resp.clicked() {
        opened = Some(d.document.id.clone());
    }
    if let Some(id) = opened {
        open(s, &id);
    }
    row_actions(resp, s, d);
}

/// One row below `STACK_BELOW`: a 96px label column, a line per column.
fn stacked(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens, d: &DocumentDecision, width: f32) {
    let value = (width - 24.0 - 108.0).max(40.0);
    let cells = Cells::new(ui, t, d, [value; 6]);
    let names = headings();
    let decision_h = cells.decided.size().y + 4.0 + cells.because.size().y;
    let heights = [
        decision_h,
        20.0,
        cells.document.size().y,
        cells.author.size().y,
        cells.date.size().y,
        cells.by.size().y,
    ];
    let height = heights.iter().sum::<f32>() + 4.0 * 5.0 + 25.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    if ui.rect_contains_pointer(rect) {
        ui.painter().rect_filled(rect, 0.0, t.c.hover_bg_subtle);
    }
    rule(ui, t, rect);
    let x = rect.left() + 120.0;
    let mut y = rect.top() + 12.0;
    let mut tops = [0.0; 6];
    for (i, name) in names.into_iter().enumerate() {
        tops[i] = y;
        ui.painter().text(
            pos2(rect.left() + 12.0, y + 10.0),
            egui::Align2::LEFT_CENTER,
            name,
            Type::Caption.font(),
            t.c.text_dim,
        );
        y += heights[i] + 4.0;
    }
    let id = resp.id;
    let mut opened = None;
    let under = tops[0] + cells.decided.size().y + 4.0;
    if link(ui, cells.decided, pos2(x, tops[0]), id.with("decided")).clicked() {
        opened = Some(d.document.id.clone());
    }
    ui.painter()
        .galley(pos2(x, under), cells.because, t.c.text_dim);
    let mut chip = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_size(pos2(x, tops[1]), vec2(value, 20.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    status_chip(&mut chip, t, d.status);
    for (galley, y) in [
        (cells.document, tops[2]),
        (cells.author, tops[3]),
        (cells.date, tops[4]),
    ] {
        ui.painter().galley(pos2(x, y), galley, t.c.text_muted);
    }
    match &d.superseded_by {
        Some(by) => {
            if link(ui, cells.by, pos2(x, tops[5]), id.with("by")).clicked() {
                opened = Some(by.id.clone());
            }
        }
        None => {
            ui.painter()
                .galley(pos2(x, tops[5]), cells.by, t.c.text_faint);
        }
    }
    if resp.clicked() {
        opened = Some(d.document.id.clone());
    }
    if let Some(id) = opened {
        open(s, &id);
    }
    row_actions(resp, s, d);
}
