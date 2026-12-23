//! What goes along with the message, above the text: `/add-dir` directories, documents and choices, then the attached files.
use egui::text::{LayoutJob, TextFormat, TextWrapping};

use super::*;
use crate::chat_state::short_dir;
use crate::doc_refs::{MessageRef, truncate_for_display};
use crate::documents_state::DocsAction;
use crate::i18n::{t as tr, tf};
use crate::views::chat::composer_extras::strip;
use crate::views::chat::doc_card;
use crate::views::chat::transcript::gallery::drafts;

const CHIP_H: f32 = 22.;
const GAP: f32 = 6.;
/// Strip padding.
const PAD_X: f32 = 12.;
const PAD_Y: f32 = 6. + 2.;
/// The held note: 4px above a caption line.
const NOTE_H: f32 = 4. + 18.6;
/// Widest a chip gets.
const DIR_MAX_W: f32 = 260.;

#[derive(Debug, Clone, PartialEq)]
enum Chip {
    Dir(String),
    /// `doc_title` is the source document of a choice, once known.
    Ref {
        index: usize,
        to: MessageRef,
        doc_title: Option<String>,
    },
}

impl Chip {
    fn glyph(&self) -> &'static str {
        match self {
            Chip::Dir(_) => "folder",
            Chip::Ref { to, .. } => match to {
                MessageRef::Doc(_) => "docs",
                MessageRef::Choice(_) => "reply-into",
            },
        }
    }

    /// Space left of the icon and right of the text, the border included.
    fn insets(&self, removable: bool) -> (f32, f32) {
        match self {
            Chip::Dir(_) => (9., 5. + 16. + 7.),
            Chip::Ref { .. } if removable => (7., 4. + 16. + 5.),
            Chip::Ref { .. } => (7., 5.),
        }
    }

    fn document(&self) -> Option<&str> {
        match self {
            Chip::Dir(_) => None,
            Chip::Ref { to, .. } => match to {
                MessageRef::Doc(d) => Some(&d.document_id),
                MessageRef::Choice(c) => c.document_id.as_deref(),
            },
        }
    }

    fn remove(&self, cs: &str) -> Action {
        let chat_session_id = cs.to_string();
        match self {
            Chip::Dir(path) => Action::RemoveSessionDir {
                chat_session_id,
                path: path.clone(),
            },
            Chip::Ref { index, .. } => Action::Documents(DocsAction::RemoveRef {
                chat_session_id,
                index: *index,
            }),
        }
    }

    fn open(&self) -> Option<Action> {
        Some(Action::Documents(DocsAction::Open {
            id: self.document()?.to_string(),
            number: self.version(),
            prefer_pane: true,
        }))
    }

    /// The version to open: a quote belongs to the one it was taken from.
    fn version(&self) -> Option<u32> {
        match self {
            Chip::Ref { to, .. } => match to {
                MessageRef::Doc(d) => d.quote.as_ref().map(|_| d.version),
                MessageRef::Choice(c) => c.version,
            },
            Chip::Dir(_) => None,
        }
    }

    fn text(&self, t: &ThemeTokens) -> LayoutJob {
        let mut job = LayoutJob::default();
        let caption = Type::Caption.size();
        let mut add = |space: f32, text: &str, is_mono: bool, color| {
            let font = if is_mono {
                mono(caption, Weight::Regular)
            } else {
                sans(caption, Weight::Regular)
            };
            job.append(text, space, TextFormat::simple(font, color));
        };
        let (ink, muted) = (t.c.text_primary, t.c.text_muted);
        match self {
            Chip::Dir(path) => add(0., &short_dir(path), true, ink),
            Chip::Ref { to, .. } => match to {
                MessageRef::Doc(d) => {
                    let title = d.title.trim();
                    let title = if title.is_empty() {
                        tr("documents", "ask.untitled").to_string()
                    } else {
                        truncate_for_display(title, 48)
                    };
                    add(0., &title, false, ink);
                    add(5., &format!("v{}", d.version), true, muted);
                    if let Some(quote) = &d.quote {
                        let quote = truncate_for_display(quote, 80);
                        add(5., &format!("“{quote}”"), false, muted);
                    }
                }
                MessageRef::Choice(c) => {
                    let option = format!("{} · {}", c.option_id, c.option_name);
                    let caption = truncate_for_display(&c.caption, 48);
                    add(0., tr("documents", "ask.choice_prefix"), false, muted);
                    add(4., &truncate_for_display(&option, 48), false, ink);
                    let from = tf("documents", "ask.choice_from", &[("caption", &caption)]);
                    add(4., &from, false, muted);
                    if let Some(version) = c.version {
                        add(
                            5.,
                            &truncate_for_display(&self.doc_name(), 32),
                            false,
                            muted,
                        );
                        add(5., &format!("v{version}"), true, muted);
                    }
                }
            },
        }
        job
    }

    fn doc_name(&self) -> String {
        match self {
            Chip::Ref {
                doc_title: Some(title),
                ..
            } => title.clone(),
            _ => tr("documents", "ask.choice_document").to_string(),
        }
    }

    fn tip(&self) -> String {
        match self {
            Chip::Dir(path) => path.clone(),
            Chip::Ref { to, .. } => match to {
                MessageRef::Doc(d) => {
                    let args: [(&str, &dyn std::fmt::Display); 3] = [
                        ("title", &d.title),
                        ("version", &d.version),
                        ("quote", &d.quote.as_deref().unwrap_or_default()),
                    ];
                    let key = if d.quote.is_some() {
                        "ask.pill_quote_title"
                    } else {
                        "ask.pill_mention_title"
                    };
                    tf("documents", key, &args)
                }
                MessageRef::Choice(c) => {
                    let option = format!("{} · {}", c.option_id, c.option_name);
                    let title = self.doc_name();
                    match (c.document_id.as_ref(), c.version) {
                        (Some(_), Some(version)) => tf(
                            "documents",
                            "ask.choice_title_in_document",
                            &[
                                ("option", &option),
                                ("caption", &c.caption),
                                ("title", &title),
                                ("version", &version),
                            ],
                        ),
                        _ => tf(
                            "documents",
                            "ask.choice_title",
                            &[("option", &option), ("caption", &c.caption)],
                        ),
                    }
                }
            },
        }
    }

    fn layout(
        &self,
        ui: &Ui,
        t: &ThemeTokens,
        avail: f32,
        removable: bool,
    ) -> (std::sync::Arc<egui::Galley>, f32) {
        let (left, right) = self.insets(removable);
        let around = left + 14. + 5. + right;
        let max = match self {
            Chip::Dir(_) => DIR_MAX_W.min(avail),
            Chip::Ref { .. } => avail,
        };
        let mut job = self.text(t);
        job.wrap = TextWrapping {
            max_width: (max - around).max(8.),
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let g = ui.fonts_mut(|f| f.layout_job(job));
        let w = around + g.size().x;
        (g, w)
    }
}

fn dirs(s: &AppState, cs: &str) -> Vec<Chip> {
    let dirs = s.agents.session_dirs.get(cs).into_iter().flatten();
    dirs.cloned().map(Chip::Dir).collect()
}

fn refs(ui: &Ui, s: &AppState, cs: &str) -> Vec<Chip> {
    let refs = s.documents.refs.get(cs).into_iter().flatten().cloned();
    refs.enumerate()
        .map(|(index, to)| chip(ui, &s.documents.cards, index, to))
        .collect()
}

fn chip(ui: &Ui, docs: &doc_card::Cards, index: usize, to: MessageRef) -> Chip {
    let doc_title = match &to {
        MessageRef::Choice(c) => c
            .document_id
            .as_deref()
            .and_then(|id| doc_card::document_title(ui, docs, id)),
        MessageRef::Doc(_) => None,
    };
    Chip::Ref {
        index,
        to,
        doc_title,
    }
}

/// Place chips left to right, wrapping at `avail`. Returns each chip's
/// `(row, x)` and the row count.
fn flow(widths: &[f32], avail: f32, gap: f32) -> (Vec<(usize, f32)>, usize) {
    let mut out = Vec::with_capacity(widths.len());
    let (mut row, mut x) = (0usize, 0.0f32);
    for &w in widths {
        if x > 0.0 && x + w > avail {
            row += 1;
            x = 0.0;
        }
        out.push((row, x));
        x += w + gap;
    }
    let rows = if widths.is_empty() { 0 } else { row + 1 };
    (out, rows)
}

fn block_h(ui: &Ui, t: &ThemeTokens, chips: &[Chip], width: f32) -> f32 {
    if chips.is_empty() {
        return 0.;
    }
    let avail = width - PAD_X * 2.;
    let widths = chips.iter().map(|c| c.layout(ui, t, avail, true).1);
    PAD_Y + rows_h(flow(&widths.collect::<Vec<_>>(), avail, GAP).1)
}

fn rows_h(rows: usize) -> f32 {
    rows as f32 * (CHIP_H + GAP) - GAP
}

/// The pills of a sent message. Returns the document and version of the one
/// clicked.
pub(crate) fn sent(
    ui: &mut Ui,
    t: &ThemeTokens,
    refs: &[MessageRef],
    message_id: &str,
    docs: &doc_card::Cards,
) -> Option<(String, Option<u32>)> {
    let refs = refs.iter().cloned().enumerate();
    let chips: Vec<_> = refs.map(|(index, to)| chip(ui, docs, index, to)).collect();
    let avail = ui.available_width();
    let widths = chips.iter().map(|c| c.layout(ui, t, avail, false).1);
    let height = rows_h(flow(&widths.collect::<Vec<_>>(), avail, GAP).1);
    let (area, _) = ui.allocate_exact_size(vec2(avail, height), Sense::hover());
    let mut clicked = None;
    block(
        ui,
        t,
        &chips,
        area.min,
        avail,
        message_id,
        false,
        |chip, _| {
            clicked = chip.document().map(|id| (id.to_owned(), chip.version()));
        },
    );
    clicked
}

/// Documents stay behind when the draft is a command, and the note stays
/// after it was sent until the pills change.
fn held(s: &AppState, ws: &str, cs: &str) -> bool {
    let Some(refs) = s.documents.refs.get(cs).filter(|r| !r.is_empty()) else {
        return false;
    };
    let command = s.composers.get(cs).is_some_and(|c| {
        let text = c.text.trim();
        c.input.shell || (!text.is_empty() && crate::state_send::slash::is_command(s, ws, cs, text))
    });
    command || s.documents.held.get(cs) == Some(refs)
}

/// The note keeps its place while the rows above it scroll.
pub(super) fn note_height(s: &AppState, ws: &str, cs: &str) -> f32 {
    if held(s, ws, cs) { NOTE_H } else { 0. }
}

/// The directory and reference rows, without the files.
fn chips_h(ui: &Ui, t: &ThemeTokens, s: &AppState, cs: &str, width: f32) -> f32 {
    block_h(ui, t, &dirs(s, cs), width) + block_h(ui, t, &refs(ui, s, cs), width)
}

/// Height of the rows above the text, the note aside (0 when there are none).
pub(super) fn height(ui: &Ui, t: &ThemeTokens, s: &AppState, cs: &str, width: f32) -> f32 {
    chips_h(ui, t, s, cs, width) + drafts::height(s, cs)
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, rect: Rect, ws: &str, cs: &str) {
    let h = chips_h(ui, t, s, cs, rect.width());
    let mut files = rect;
    if h > 0. {
        // The files keep a row of their own when both don't fit.
        let held = note_height(s, ws, cs);
        let room = rect.height() - drafts::height(s, cs).min(54.) - held;
        files.min.y += h.min(room.max(0.));
        let area = Rect::from_min_max(rect.min, pos2(rect.right(), files.top()));
        let id = Id::unique(("attachment-strip", cs));
        strip(ui, id, area, h, |ui, r| rows(ui, s, t, r, cs));
        if held > 0. {
            note(ui, s, t, rect, files.top(), cs);
            files.min.y += held;
        }
    }
    if drafts::height(s, cs) > 0. {
        drafts::show(ui, s, t, files, cs);
    }
}

fn rows(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, rect: Rect, cs: &str) {
    let mut top = rect.top();
    let mut actions = Vec::new();
    for chips in [dirs(s, cs), refs(ui, s, cs)] {
        if chips.is_empty() {
            continue;
        }
        let at = pos2(rect.left() + PAD_X, top + 6.);
        let avail = rect.width() - PAD_X * 2.;
        block(ui, t, &chips, at, avail, cs, true, |chip, close| {
            actions.extend(if close {
                Some(chip.remove(cs))
            } else {
                chip.open()
            });
        });
        top += block_h(ui, t, &chips, rect.width());
    }
    for a in actions {
        s.act(a);
    }
}

fn note(ui: &Ui, s: &AppState, t: &ThemeTokens, rect: Rect, top: f32, cs: &str) {
    let mut refs = s.documents.refs.get(cs).into_iter().flatten();
    let key = if refs.any(|r| matches!(r, MessageRef::Choice(_))) {
        "ask.held_for_command_mixed"
    } else {
        "ask.held_for_command"
    };
    let g = crate::ui::primitives::truncated(
        ui,
        tr("documents", key),
        sans(Type::Caption.size(), Weight::Regular),
        t.c.text_muted,
        rect.width() - PAD_X * 2.,
    );
    // Above the 2px under the last row.
    let y = top - 2. + 4. + 9.3 - g.size().y / 2.;
    ui.painter()
        .galley(pos2(rect.left() + PAD_X, y), g, t.c.text_muted);
}

/// Draw the pills; `on` gets a clicked one and whether its × was hit.
#[allow(clippy::too_many_arguments)]
fn block(
    ui: &mut Ui,
    t: &ThemeTokens,
    chips: &[Chip],
    at: egui::Pos2,
    avail: f32,
    salt: &str,
    removable: bool,
    mut on: impl FnMut(&Chip, bool),
) {
    let laid = chips.iter().map(|c| c.layout(ui, t, avail, removable));
    let laid: Vec<_> = laid.collect();
    let widths: Vec<f32> = laid.iter().map(|(_, w)| *w).collect();
    let (places, _) = flow(&widths, avail, GAP);
    for ((chip, (text, w)), (row, x)) in chips.iter().zip(laid).zip(places) {
        let min = pos2(at.x + x, at.y + row as f32 * (CHIP_H + GAP));
        let r = Rect::from_min_size(min, vec2(w, CHIP_H));
        let id = Id::unique(("chip", salt, format!("{chip:?}")));
        let (left, right) = chip.insets(removable);
        let cy = r.center().y;
        // Only the × is a Tab stop.
        let body = ui.interact(r, id, Sense::CLICK);
        let close = removable.then(|| {
            let x = r.right() - right + (right - 16.) / 2. - 0.5;
            let mark = Rect::from_min_size(pos2(x, cy - 8.), Vec2::splat(16.));
            let close = ui.interact(mark, id.with("x"), Sense::click());
            close.on_hover_cursor(egui::CursorIcon::PointingHand)
        });
        let p = ui.painter();
        let edge = Stroke::new(1., t.c.border_subtle);
        p.rect(r, 6., t.c.surface_raised, edge, StrokeKind::Inside);
        let icon = Rect::from_min_size(pos2(r.left() + left, cy - 7.), Vec2::splat(14.));
        icons::paint(p, icon, chip.glyph(), t.c.text_muted);
        let start = pos2(icon.right() + 5., cy - text.size().y / 2.);
        let on_close = close.as_ref().is_some_and(|c| c.hovered());
        if chip.document().is_some() && body.hovered() && !on_close {
            let y = start.y + text.size().y - 1.;
            let line = Stroke::new(1., t.c.text_primary);
            p.hline(start.x..=start.x + text.size().x, y, line);
        }
        p.galley(start, text, t.c.text_primary);
        let closed = close.is_some_and(|close| {
            let ink = if close.hovered() || close.has_focus() {
                p.rect_filled(close.rect, 4., t.c.hover_bg);
                t.c.text_primary
            } else {
                t.c.text_muted
            };
            icons::paint(p, close.rect.shrink(1.), "close", ink);
            let close = match chip {
                Chip::Dir(path) => {
                    let name = tf("chat", "session_dir_remove_aria", &[("path", path)]);
                    close
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                    close.on_hover_text(name)
                }
                Chip::Ref { .. } => {
                    let title = chip.tip();
                    let name = tf("documents", "ask.pill_remove", &[("title", &title)]);
                    close
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                    close.on_hover_text(name)
                }
            };
            close.clicked()
        });
        let body = match chip.document() {
            Some(_) => body.on_hover_cursor(egui::CursorIcon::PointingHand),
            None => body,
        };
        let body = body.on_hover_text(chip.tip());
        if closed || body.clicked() {
            on(chip, closed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chips_wrap_onto_new_rows() {
        let (pos, rows) = flow(&[100.0, 100.0, 100.0], 250.0, 6.0);
        assert_eq!(rows, 2);
        assert_eq!(pos, vec![(0, 0.0), (0, 106.0), (1, 0.0)]);
        let (_, rows) = flow(&[], 250.0, 6.0);
        assert_eq!(rows, 0);
        // A chip wider than the row still gets a row of its own.
        let (pos, rows) = flow(&[400.0, 10.0], 250.0, 6.0);
        assert_eq!((pos[1], rows), ((1, 0.0), 2));
    }

    #[test]
    fn chip_labels() {
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let text = |chip: Chip| chip.text(&t).text;
        assert_eq!(text(Chip::Dir("/a/b/c".into())), "b/c");
        let id = "01234567-89ab-cdef-0123-456789abcdef";
        let doc = crate::doc_refs::make_doc_ref(id, "Plan", 3, Some("ship it")).unwrap();
        let to = MessageRef::Doc(doc);
        let chip = |to| Chip::Ref {
            index: 0,
            to,
            doc_title: None,
        };
        assert_eq!(text(chip(to)), "Planv3“ship it”");
        // A pick from a document names it and the version.
        let doc = Some((id, 2));
        let pick = crate::doc_refs::make_choice_ref("B", "Later", "Runs", doc).unwrap();
        let pick = chip(MessageRef::Choice(pick));
        assert!(pick.text(&t).text.ends_with("documentv2"));
        assert_eq!(
            pick.tip(),
            "Choose B · Later from “Runs” in document, version 2"
        );
    }
}
