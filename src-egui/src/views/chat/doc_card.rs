//! A `doc_create`, `doc_edit` or `doc_replace` call in the transcript: a card for each state instead of the tool's HTML.
//! The transcript has no `AppState`, so clicks and loads are queued in context
//! memory and [`drain`]ed by the app each frame.

mod model;

use std::collections::{HashMap, HashSet};

use claudette::model::Document;
use egui::{Align, Frame, Id, Layout, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};

use model::Warning;
pub use model::{Card, card, conflict_retry, row_summary};

use crate::backend::Command;
use crate::backend::documents::DocsCmd;
use crate::documents_state::DocsAction;
use crate::i18n::{t as tr, tf};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::modal::Confirm;
use crate::ui::primitives::{Button, label, radius, text, text_font};
use crate::views::documents::thumbnail;
use crate::views::settings::sections::workspace::storage_model::format_bytes;

const NS: &str = "documents";
/// At most this many warnings, and Allow host buttons, on one card.
const MAX_SHOWN: usize = 5;

/// What the cards know about documents, beside the library's own state.
#[derive(Debug, Default)]
pub struct Cards {
    /// Looked-up documents; `None` once one is known to be gone.
    pub records: HashMap<String, Option<Document>>,
    pub requested: HashSet<String>,
    /// Hosts the user allowed from a card, or why it failed.
    pub allowed: HashMap<String, Result<(), String>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Intent {
    Load(String),
    Thumbnail(String, u32),
    Stop(String),
    Open(String, Option<u32>),
    History(String, Option<u32>, Option<u32>),
    ConfirmHost(String),
}

fn outbox() -> Id {
    Id::unique("document-card-intents")
}

fn push(ui: &Ui, intent: Intent) {
    ui.data_mut(|d| {
        d.get_temp_mut_or_default::<Vec<Intent>>(outbox())
            .push(intent)
    });
}

pub fn drain(s: &mut AppState, ctx: &egui::Context) {
    let intents = ctx
        .data_mut(|d| d.remove_temp::<Vec<Intent>>(outbox()))
        .unwrap_or_default();
    for intent in intents {
        apply(s, intent);
    }
}

fn apply(s: &mut AppState, intent: Intent) {
    match intent {
        Intent::Load(id) => {
            if s.documents.cards.requested.insert(id.clone()) {
                s.send(Command::Documents(DocsCmd::Record { id }));
            }
        }
        Intent::Thumbnail(id, number) => {
            if s.documents.thumbnails.request(&(id.clone(), number)) {
                s.send(Command::Documents(DocsCmd::Thumbnail { id, number }));
            }
        }
        Intent::Stop(cs) => s.act(Action::Stop(cs)),
        Intent::Open(id, number) => s.act(Action::Documents(DocsAction::Open {
            id,
            number,
            prefer_pane: true,
        })),
        Intent::History(id, number, compare) => {
            let tab = s.documents.tab;
            crate::documents_state::apply(s, DocsAction::OpenLibrary(tab));
            crate::documents_state::apply(
                s,
                DocsAction::Open {
                    id,
                    number,
                    prefer_pane: false,
                },
            );
            if let (Some(from), Some(r)) = (compare, s.documents.reader.as_mut()) {
                r.show_diff = true;
                r.diff_from = Some(from);
            }
        }
        Intent::ConfirmHost(host) => {
            s.confirm = Some(Confirm {
                title: tr(NS, "chat.allow_host_title").into(),
                body: format!("{}\n\n{host}", tr(NS, "chat.allow_host_body")),
                confirm: tr(NS, "chat.allow_host_confirm").into(),
                danger: false,
                action: Action::Documents(DocsAction::AllowHost(host)),
            });
        }
    }
}

/// The looked-up document: `None` while unknown, `Some(None)` when gone.
fn lookup<'a>(ui: &Ui, docs: &'a Cards, id: Option<&str>) -> Option<Option<&'a Document>> {
    let id = id?;
    let known = docs.records.get(id);
    if known.is_none() && !docs.requested.contains(id) {
        push(ui, Intent::Load(id.to_owned()));
    }
    known.map(Option::as_ref)
}

/// A document's title for a pill that only holds its id; asks for the record
/// once.
pub(super) fn document_title(ui: &Ui, docs: &Cards, id: &str) -> Option<String> {
    let title = &lookup(ui, docs, Some(id))??.title;
    (!title.trim().is_empty()).then(|| title.clone())
}

/// Where the card sits: what Stop acts on and what the thumbnail reads.
pub struct Cx<'a> {
    pub t: &'a ThemeTokens,
    pub chat_session: &'a str,
    pub docs: &'a Cards,
    pub thumbnails: &'a thumbnail::Cache,
    /// The later save that retried this call's conflict.
    pub retry: Option<(u32, u32)>,
}

pub fn show(ui: &mut Ui, cx: &Cx, key: &str, card: &Card) {
    ui.add_space(4.0);
    ui.push_id(("doc-card", key), |ui| body(ui, cx, card));
    ui.add_space(4.0);
}

fn surface(ui: &mut Ui, t: &ThemeTokens, quiet: bool, margin: Margin, add: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    let fill = if quiet {
        egui::Color32::TRANSPARENT
    } else {
        t.c.surface_raised
    };
    Frame::NONE
        .fill(fill)
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.lg))
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_width((width - f32::from(margin.left) - f32::from(margin.right) - 2.0).max(0.0));
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            // Rows are as tall as their text.
            ui.spacing_mut().interact_size.y = 0.0;
            add(ui);
        });
}

const PAD: Margin = Margin::symmetric(16, 12);
/// `.thumbnailSlot`: the picture's column, with its right border.
const SLOT: f32 = 150.0;

fn heading(ui: &mut Ui, t: &ThemeTokens, value: &str) {
    ui.add(egui::Label::new(text(value, Type::BodyStrong, t.c.text_primary)).truncate());
}

fn chip(ui: &mut Ui, t: &ThemeTokens, value: String, warn: bool) {
    let (color, border) = if warn {
        (t.c.accent_warning, t.c.accent_warning)
    } else {
        (t.c.text_muted, t.c.border_subtle)
    };
    Frame::NONE
        .stroke(Stroke::new(1.0, border))
        .corner_radius(255)
        .inner_margin(Margin::symmetric(8, 0))
        .show(ui, |ui| {
            label(ui, text_font(value, mono(11.0, Weight::Regular), color));
        });
}

fn detail(ui: &mut Ui, t: &ThemeTokens, value: &str) {
    if value.is_empty() {
        return;
    }
    let format = egui::TextFormat {
        line_height: Some(16.0),
        ..egui::TextFormat::simple(Type::Caption.font(), t.c.text_dim)
    };
    let mut job = egui::text::LayoutJob::single_section(value.to_owned(), format);
    job.wrap.max_width = ui.available_width();
    job.wrap.max_rows = 4;
    ui.add(egui::Label::new(job));
}

fn icon(ui: &mut Ui, t: &ThemeTokens, name: &str, warn: bool) {
    let color = if warn {
        t.c.accent_warning
    } else {
        t.c.text_muted
    };
    crate::ui::icons::icon(ui, name, 14.0, color);
}

fn title_of(title: Option<&str>) -> &str {
    title
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| tr(NS, "chat.untitled"))
}

fn button(ui: &mut Ui, t: &ThemeTokens, value: &str) -> bool {
    Button::new(value).small().show(ui, t).clicked()
}

fn unavailable(ui: &mut Ui, t: &ThemeTokens, title: Option<&str>) {
    surface(ui, t, true, PAD, |ui| {
        ui.horizontal(|ui| {
            icon(ui, t, "docs", false);
            heading(ui, t, title_of(title));
        });
        detail(ui, t, tr(NS, "chat.unavailable"));
    });
}

fn warning_lines(ui: &mut Ui, t: &ThemeTokens, warnings: &[Warning]) {
    for w in warnings.iter().take(MAX_SHOWN) {
        detail(ui, t, &w.message);
    }
    if let Some(more) = warnings.len().checked_sub(MAX_SHOWN).filter(|n| *n > 0) {
        detail(ui, t, &tf(NS, "chat.more_warnings", &[("count", &more)]));
    }
}

/// The publish checks' notes: a quiet count that expands.
fn check_notes(ui: &mut Ui, t: &ThemeTokens, notes: &[Warning]) {
    if notes.is_empty() {
        return;
    }
    let id = ui.scope_id().with("notes");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let count = tf(NS, "lifecycle.notes", &[("count", &notes.len())]);
    let toggle = egui::Label::new(text(count, Type::Caption, t.c.text_dim).underline())
        .selectable(false)
        .sense(Sense::click());
    let toggle = ui
        .add(toggle)
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if toggle.clicked() {
        open = !open;
        super::transcript::hold::hold(ui);
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if open {
        warning_lines(ui, t, notes);
    }
}

fn allow_host(ui: &mut Ui, cx: &Cx, host: &str, named: bool) {
    let t = cx.t;
    let host = host.trim().to_owned();
    if !claudette::documents::settings::is_valid_host(&host) {
        detail(ui, t, tr(NS, "chat.allow_host_invalid"));
        return;
    }
    let failed = match cx.docs.allowed.get(&host) {
        Some(Ok(())) => {
            label(
                ui,
                text(tr(NS, "chat.allow_host_done"), Type::Caption, t.c.text_dim),
            );
            return;
        }
        Some(Err(e)) => Some(e),
        None => None,
    };
    let name = if named {
        tf(NS, "chat.allow_named_host", &[("host", &host)])
    } else {
        tr(NS, "chat.allow_host").to_owned()
    };
    let response = Button::new(&name).small().show(ui, t);
    let hint = tf(NS, "chat.allow_host_aria", &[("host", &host)]);
    if response.on_hover_text(hint).clicked() {
        push(ui, Intent::ConfirmHost(host));
    }
    if let Some(error) = failed {
        let message = tf(NS, "chat.allow_host_failed", &[("error", error)]);
        label(ui, text(message, Type::Caption, t.c.accent_error));
    }
}

fn host_buttons(ui: &mut Ui, cx: &Cx, warnings: &[Warning]) {
    let mut hosts: Vec<&str> = Vec::new();
    for host in warnings.iter().filter_map(|w| w.host.as_deref()) {
        if !host.is_empty() && !hosts.contains(&host) {
            hosts.push(host);
        }
    }
    for host in hosts.iter().take(MAX_SHOWN) {
        allow_host(ui, cx, host, hosts.len() > 1);
    }
    if let Some(more) = hosts.len().checked_sub(MAX_SHOWN).filter(|n| *n > 0) {
        detail(ui, cx.t, &tf(NS, "chat.more_hosts", &[("count", &more)]));
    }
}

/// The page sketch for a version, or a placeholder until it loads.
fn miniature(ui: &Ui, cx: &Cx, rect: Rect, id: &str, version: Option<u32>) {
    let page = version.and_then(|v| {
        let key = (id.to_owned(), v);
        let page = cx.thumbnails.page(&key);
        if page.is_none() && ui.is_rect_visible(rect) {
            push(ui, Intent::Thumbnail(key.0, key.1));
        }
        page
    });
    thumbnail::draw(ui, cx.t, rect, version.map(|v| (id, v)), page);
}

fn body(ui: &mut Ui, cx: &Cx, card: &Card) {
    let t = cx.t;
    match card {
        Card::Writing {
            title,
            id,
            streamed,
        } => {
            let record = lookup(ui, cx.docs, id.as_deref().filter(|_| title.is_none()));
            let title = title
                .as_deref()
                .or_else(|| record.flatten().map(|d| d.title.as_str()));
            surface(ui, t, false, PAD, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    stripes(ui, t);
                    ui.vertical(|ui| {
                        ui.set_width((ui.available_width() - 80.0).max(0.0));
                        ui.horizontal(|ui| {
                            heading(ui, t, tr(NS, "chat.writing"));
                            let (r, _) = ui.allocate_exact_size(vec2(9.0, 9.0), Sense::hover());
                            agent_status::paint(ui, r, t, AgentState::Running, GlyphSize::X1, true);
                        });
                        ui.horizontal_wrapped(|ui| {
                            if let Some(title) = title {
                                label(ui, text(title, Type::Caption, t.c.text_muted));
                            }
                            if let Some(bytes) = streamed {
                                let size = format_bytes(*bytes);
                                let so_far = tf(NS, "chat.bytes_so_far", &[("size", &size)]);
                                label(ui, text(so_far, Type::Meta, t.c.text_faint));
                            }
                        });
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let stop = Button::new(tr(NS, "chat.stop"))
                            .small()
                            .icon("stop")
                            .show(ui, t);
                        if stop.on_hover_text(tr(NS, "chat.stop_aria")).clicked() {
                            push(ui, Intent::Stop(cx.chat_session.to_owned()));
                        }
                    });
                });
            });
        }
        Card::Failed { id, title, message } => {
            let record = lookup(ui, cx.docs, id.as_deref().filter(|_| title.is_none()));
            let title = title
                .as_deref()
                .or_else(|| record.flatten().map(|d| d.title.as_str()));
            surface(ui, t, true, PAD, |ui| {
                ui.horizontal(|ui| {
                    icon(ui, t, "docs", false);
                    label(
                        ui,
                        text(tr(NS, "chat.not_saved"), Type::Body, t.c.text_muted),
                    );
                    if let Some(title) = title {
                        label(ui, text(title, Type::Body, t.c.text_muted));
                    }
                });
                detail(ui, t, message);
            });
        }
        Card::Published {
            id,
            version,
            title,
            description,
            size,
            libraries,
            warnings,
            notes,
        } => {
            let record = lookup(ui, cx.docs, id.as_deref());
            let Some(id) = id.as_ref().filter(|_| record != Some(None)) else {
                unavailable(ui, t, title.as_deref());
                return;
            };
            let warned = !warnings.is_empty();
            surface(ui, t, false, Margin::ZERO, |ui| {
                let card = ui.max_rect();
                let slot = ui.painter().add(egui::Shape::Noop);
                let mut room = card;
                room.min = pos2(card.left() + SLOT + 12.0, ui.cursor().top());
                let mut column = ui.new_child(egui::UiBuilder::new().max_rect(room));
                let text = Frame::NONE.inner_margin(PAD).show(&mut column, |ui| {
                    ui.set_width(ui.available_width());
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            icon(ui, t, if warned { "warning" } else { "docs" }, warned);
                            heading(ui, t, title_of(title.as_deref()));
                            if let Some(v) = version {
                                chip(ui, t, tf(NS, "chat.version", &[("version", v)]), false);
                            }
                        });
                        if let Some(d) = description {
                            detail(ui, t, d);
                        }
                        let meta: Vec<String> = size
                            .iter()
                            .map(|b| format_bytes(*b))
                            .chain(libraries.iter().cloned())
                            .collect();
                        if !meta.is_empty() {
                            label(ui, text(meta.join("   "), Type::Meta, t.c.text_faint));
                        }
                        warning_lines(ui, t, warnings);
                        check_notes(ui, t, notes);
                        ui.horizontal_wrapped(|ui| {
                            let open = if warned {
                                "chat.open_anyway"
                            } else {
                                "chat.open"
                            };
                            if button(ui, t, tr(NS, open)) {
                                push(ui, Intent::Open(id.clone(), *version));
                            }
                            if warned {
                                host_buttons(ui, cx, warnings);
                            }
                            if button(ui, t, tr(NS, "chat.versions")) {
                                push(ui, Intent::History(id.clone(), *version, None));
                            }
                        });
                    });
                });
                ui.advance_cursor_after_rect(text.response.rect);
                // The picture sits in the middle of its column.
                let height = text.response.rect.y_range();
                let edge = Stroke::new(1.0, t.c.border_subtle);
                let line = egui::Shape::vline(card.left() + SLOT - 0.5, height, edge);
                ui.painter().set(slot, line);
                let width = SLOT - 17.0;
                let size = vec2(width, width * 10.0 / 16.0);
                let at = pos2(card.left() + 8.0, height.center() - size.y / 2.0);
                miniature(ui, cx, Rect::from_min_size(at, size), id, *version);
            });
        }
        Card::Revision {
            id,
            from,
            version,
            title,
            churn,
            summary,
            warnings,
            notes,
        } => {
            let record = lookup(ui, cx.docs, id.as_deref());
            let Some(id) = id.as_ref().filter(|_| record != Some(None)) else {
                unavailable(ui, t, title.as_deref());
                return;
            };
            let warned = !warnings.is_empty();
            surface(ui, t, false, PAD, |ui| {
                ui.horizontal_wrapped(|ui| {
                    icon(ui, t, if warned { "warning" } else { "file-edit" }, warned);
                    heading(ui, t, title_of(title.as_deref()));
                    if let (Some(from), Some(to)) = (from, version) {
                        let range = tf(NS, "chat.version_range", &[("from", from), ("to", to)]);
                        chip(ui, t, range, false);
                    }
                    if let Some((added, removed)) = churn {
                        let font = mono(11.5, Weight::Regular);
                        let hint = tf(
                            NS,
                            "chat.churn_aria",
                            &[("added", added), ("removed", removed)],
                        );
                        ui.label(
                            egui::RichText::new(format!("+{added}"))
                                .font(font.clone())
                                .color(t.c.diff_added_text),
                        )
                        .on_hover_text(&hint);
                        ui.label(
                            egui::RichText::new(format!("\u{2212}{removed}"))
                                .font(font)
                                .color(t.c.diff_removed_text),
                        )
                        .on_hover_text(hint);
                    }
                });
                if let Some(s) = summary {
                    detail(ui, t, s);
                }
                warning_lines(ui, t, warnings);
                check_notes(ui, t, notes);
                ui.horizontal_wrapped(|ui| {
                    let open = match version {
                        _ if warned => tr(NS, "chat.open_anyway").to_owned(),
                        Some(v) => tf(NS, "chat.open_version", &[("version", v)]),
                        None => tr(NS, "chat.open").to_owned(),
                    };
                    if button(ui, t, &open) {
                        push(ui, Intent::Open(id.clone(), *version));
                    }
                    if warned {
                        host_buttons(ui, cx, warnings);
                    }
                    if from.is_some() && version.is_some() && button(ui, t, tr(NS, "chat.compare"))
                    {
                        push(ui, Intent::History(id.clone(), *version, *from));
                    }
                });
            });
        }
        Card::Conflict { id, stale, current } => {
            let record = lookup(ui, cx.docs, id.as_deref());
            let title = record.flatten().map(|d| d.title.as_str());
            let Some(id) = id.as_ref().filter(|_| record != Some(None)) else {
                unavailable(ui, t, title);
                return;
            };
            surface(ui, t, false, PAD, |ui| {
                ui.horizontal_wrapped(|ui| {
                    icon(ui, t, "history", false);
                    heading(ui, t, title_of(title));
                    if let Some(v) = stale {
                        chip(
                            ui,
                            t,
                            tf(NS, "chat.conflict_stale", &[("version", v)]),
                            true,
                        );
                    }
                });
                let line = match (cx.retry, current) {
                    (Some((from, to)), _) => {
                        tf(NS, "chat.conflict_retried", &[("from", &from), ("to", &to)])
                    }
                    (None, Some(v)) => tf(NS, "chat.conflict_body", &[("version", v)]),
                    (None, None) => tr(NS, "chat.conflict_body_unknown").to_owned(),
                };
                detail(ui, t, &line);
                if let Some((from, to)) = cx.retry {
                    let compare = tf(NS, "chat.compare_range", &[("from", &from), ("to", &to)]);
                    if button(ui, t, &compare) {
                        push(ui, Intent::History(id.clone(), Some(to), Some(from)));
                    }
                }
            });
        }
    }
}

/// The writing card's striped placeholder.
fn stripes(ui: &mut Ui, t: &ThemeTokens) {
    let (r, _) = ui.allocate_exact_size(vec2(56.0, 40.0), Sense::hover());
    ui.painter()
        .rect_filled(r, radius(t.radii.md), t.c.hover_bg_subtle);
    for i in 0..4 {
        let x = r.left() + i as f32 * 16.0;
        let bar = Rect::from_min_max(pos2(x, r.top()), pos2((x + 8.0).min(r.right()), r.bottom()));
        ui.painter().rect_filled(bar, 0, t.c.hover_bg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(ctx: &egui::Context, docs: &Cards, card: &Card) -> Vec<String> {
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let thumbnails = thumbnail::Cache::default();
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let cx = Cx {
                t: &theme,
                chat_session: "cs",
                docs,
                thumbnails: &thumbnails,
                retry: Some((2, 3)),
            };
            show(ui, &cx, "k", card);
        });
        out.textures_delta.clear();
        fn walk(shape: &egui::Shape, into: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => into.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, into)),
                _ => {}
            }
        }
        let mut found = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut found));
        found
    }

    #[test]
    fn a_card_looks_up_its_document_once_and_says_when_it_is_gone() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let mut s = AppState::default();
        let card = Card::Conflict {
            id: Some("d".into()),
            stale: Some(2),
            current: Some(3),
        };
        let shown = texts(&ctx, &s.documents.cards, &card);
        assert!(shown.iter().any(|t| t == "v2 is stale"), "{shown:?}");
        assert!(shown.iter().any(|t| t.contains("saved its edit as v3")));
        drain(&mut s, &ctx);
        assert!(s.documents.cards.requested.contains("d"));
        s.documents.cards.records.insert("d".into(), None);
        let shown = texts(&ctx, &s.documents.cards, &card);
        assert!(
            shown
                .iter()
                .any(|t| t == "This document is no longer available."),
            "{shown:?}"
        );
    }

    #[test]
    fn a_published_card_shows_its_facts_beside_the_picture() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let s = AppState::default();
        let card = Card::Published {
            id: Some("d".into()),
            version: Some(2),
            title: Some("Launch plan".into()),
            description: None,
            size: Some(10),
            libraries: vec![],
            warnings: vec![],
            notes: vec![],
        };
        let shown = texts(&ctx, &s.documents.cards, &card);
        for want in ["Launch plan", "v2", "10 B", "Open", "Versions"] {
            assert!(shown.iter().any(|t| t == want), "{want}: {shown:?}");
        }
    }

    #[test]
    fn allowing_a_host_asks_first() {
        let mut s = AppState::default();
        apply(&mut s, Intent::ConfirmHost("x.test".into()));
        let c = s.confirm.expect("a confirmation");
        assert!(c.body.ends_with("x.test"));
        assert!(matches!(c.action, Action::Documents(DocsAction::AllowHost(h)) if h == "x.test"));
    }
}
