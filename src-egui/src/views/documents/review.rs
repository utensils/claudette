//! Review columns and the narrow reader's details sheet.
use super::{model, pane::act};
use crate::backend::documents::Opened;
use crate::documents_state::{DocsAction, Reader, Target};
use crate::state::{Action, AppState};
use crate::theme::fonts::{Weight, mono, sans};
use crate::theme::{ThemeTokens, fonts::Type};
use crate::ui::primitives::{
    Button, label, paint_edge_highlight, paint_focus_ring, radius, text, text_font, truncated,
};
use claudette::model::{Document, DocumentSource, DocumentVersion};
use egui::{
    Frame, Id, Key, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};

pub(super) fn restore_label(pending: bool, from: u32, to: u32) -> String {
    if pending {
        return crate::i18n::t("documents", "review.restoring").to_owned();
    }
    crate::i18n::tf(
        "documents",
        "review.restore",
        &[("from", &from), ("to", &to)],
    )
}

pub(super) fn restore(s: &mut AppState, doc: &Document, shown: u32, reader_request: u64) {
    s.confirm = Some(crate::ui::modal::Confirm {
        title: crate::i18n::tf(
            "documents",
            "review.restore_title",
            &[("from", &shown), ("to", &(doc.current_version + 1))],
        ),
        body: crate::i18n::tf(
            "documents",
            "review.restore_body",
            &[
                ("from", &shown),
                ("to", &(doc.current_version + 1)),
                ("current", &doc.current_version),
            ],
        ),
        confirm: crate::i18n::tf(
            "documents",
            "review.restore",
            &[("from", &shown), ("to", &(doc.current_version + 1))],
        ),
        danger: false,
        action: Action::Documents(DocsAction::Restore {
            reader_request,
            id: doc.id.clone(),
            number: shown,
            base_version: doc.current_version,
        }),
    });
}

// Keep a useful preview in the middle column and fold the rails away on
// small windows.
const HISTORY: f32 = 280.;
const DETAILS: f32 = 260.;
pub(super) fn wide(width: f32) -> bool {
    width >= HISTORY + DETAILS + 320.
}

/// Whether the middle column of a three-column review is what `ui` draws in.
/// Its own width no longer says, so `columns` records it.
pub(super) fn wide_reader(ui: &Ui) -> bool {
    ui.data(|d| d.get_temp::<bool>(Id::unique("review-wide")))
        .unwrap_or(false)
}

pub(super) fn set_details(ui: &Ui, id: &str, open: bool) {
    ui.data_mut(|d| d.insert_temp(Id::unique(("review-details", id)), open));
}

pub(super) fn columns(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    r: &Reader,
    o: &Opened,
    wide: bool,
) -> Option<Ui> {
    let id = &o.document.id;
    let mut rect = ui.available_rect_before_wrap();
    ui.advance_cursor_after_rect(rect);
    ui.data_mut(|d| d.insert_temp(Id::unique("review-wide"), wide));
    if wide {
        let mut left = rect;
        left.set_right(left.left() + HISTORY);
        let mut right = rect;
        right.set_left(right.right() - DETAILS);
        rect.set_left(left.right());
        rect.set_right(right.left());
        let border = Stroke::new(1., t.c.border_subtle);
        ui.painter()
            .vline(left.right() - 0.5, left.y_range(), border);
        ui.painter()
            .vline(right.left() + 0.5, right.y_range(), border);
        history(&mut child(ui, left, "history"), s, t, r, o);
        details(&mut child(ui, right, "details"), s, t, r, o, false);
    } else if ui
        .data(|d| d.get_temp::<bool>(Id::unique(("review-details", id))))
        .unwrap_or(false)
    {
        details(&mut child(ui, rect, "details"), s, t, r, o, true);
        return None;
    }
    let mut center = child(ui, rect, "content");
    if wide {
        center.spacing_mut().item_spacing = vec2(0.0, 0.0);
        center_bar(&mut center, s, t, r, o.content.version.number);
    }
    Some(center)
}

fn child(ui: &mut Ui, rect: Rect, salt: &str) -> Ui {
    let mut child = ui.new_child(UiBuilder::new().id_salt(salt).max_rect(rect));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}

fn history(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, r: &Reader, o: &Opened) {
    let n = o.versions.len();
    let shown = o.content.version.number;
    ui.painter().rect_filled(ui.max_rect(), 0.0, t.c.sidebar_bg);
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    // Rail header: icon and title, the count at the far edge.
    let (head, _) = ui.allocate_exact_size(vec2(ui.available_width(), 42.), Sense::hover());
    crate::ui::icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(head.left() + 19., head.center().y), vec2(14., 14.)),
        "history",
        t.c.text_muted,
    );
    ui.painter().text(
        pos2(head.left() + 34., head.center().y),
        egui::Align2::LEFT_CENTER,
        crate::i18n::t("documents", "review.history"),
        Type::BodyStrong.font(),
        t.c.text_primary,
    );
    ui.painter().text(
        pos2(head.right() - 12., head.center().y),
        egui::Align2::RIGHT_CENTER,
        crate::i18n::tf("documents", "review.versions", &[("count", &n)]),
        mono(Type::Meta.size(), Weight::Regular),
        t.c.text_dim,
    );
    let uid = ui.make_persistent_id(("versions", &o.document.id));
    let focus = ui.memory(|m| m.focused());
    let mut go = None;
    let mut pick = None;
    if let Some(index) = o
        .versions
        .iter()
        .position(|v| Some(uid.with(v.number)) == focus)
    {
        ui.input_mut(|i| {
            for (key, j) in [
                (Key::ArrowUp, index.saturating_sub(1)),
                (Key::ArrowDown, (index + 1).min(n - 1)),
                (Key::Home, 0),
                (Key::End, n - 1),
            ] {
                if i.consume_key(egui::Modifiers::NONE, key) {
                    go = Some(j);
                }
            }
            if i.consume_key(egui::Modifiers::NONE, Key::Space) {
                pick = Some((o.versions[index].number, true));
            }
        });
    }
    ScrollArea::vertical()
        .id_salt(uid)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.;
            for (i, v) in o.versions.iter().enumerate() {
                let id = uid.with(v.number);
                let (_, rect) = ui.allocate_space(vec2(ui.available_width(), 54.4));
                let resp = ui
                    .interact(rect, id, Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if go == Some(i) {
                    resp.request_focus();
                    resp.scroll_to_me(None);
                }
                if resp.clicked() {
                    let compare =
                        ui.input(|i| i.modifiers.shift || i.modifiers.command || i.modifiers.ctrl);
                    resp.request_focus();
                    pick = Some((v.number, compare));
                }
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                let selected =
                    v.number == shown || (r.show_diff && r.diff_base() == Some(v.number));
                let p = ui.painter();
                if selected {
                    p.rect_filled(rect, 0., t.c.hover_bg);
                } else if resp.hovered() {
                    p.rect_filled(rect, 0., t.c.hover_bg_subtle);
                }
                p.hline(
                    rect.x_range(),
                    rect.top() + 0.5,
                    Stroke::new(1.0, t.c.border_subtle),
                );
                if resp.has_focus() {
                    p.rect_stroke(
                        rect,
                        0.,
                        Stroke::new(2., t.c.focus_ring),
                        StrokeKind::Inside,
                    );
                }
                let summary = match v.restored_from {
                    Some(k) => crate::i18n::tf("documents", "review.restored_from", &[("n", &k)]),
                    None => v
                        .change_summary
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| crate::i18n::t("documents", "review.no_summary").into()),
                };
                let meta = super::wording::author_line(v);
                let when = model::time_ago(&v.created_at, chrono::Utc::now());
                let top_y = rect.top() + 19.;
                let number = p.layout_no_wrap(
                    crate::i18n::tf("documents", "review.version", &[("n", &v.number)]),
                    mono(Type::Caption.size(), Weight::Regular),
                    t.c.text_primary,
                );
                let x = rect.left() + 12.;
                let summary_x = x + number.size().x + 8.;
                p.galley(
                    pos2(x, top_y - number.size().y / 2.),
                    number,
                    t.c.text_primary,
                );
                let badge = if r.show_diff && selected {
                    let key = if v.number == shown {
                        "review.side_to"
                    } else {
                        "review.side_from"
                    };
                    Some(crate::i18n::tf("documents", key, &[("n", &v.number)]))
                } else if v.number == o.document.current_version {
                    Some(crate::i18n::t("documents", "review.current_badge").to_owned())
                } else {
                    None
                };
                let mut right = rect.right() - 12.;
                if let Some(badge) = badge {
                    let g = p.layout_no_wrap(
                        badge,
                        sans(Type::Meta.size(), Weight::Regular),
                        t.c.text_muted,
                    );
                    let pill = Rect::from_min_size(
                        pos2(right - g.size().x - 18., top_y - 9.),
                        vec2(g.size().x + 18., 18.),
                    );
                    p.rect_stroke(
                        pill,
                        radius(999.),
                        Stroke::new(1.0, t.c.border_subtle),
                        StrokeKind::Inside,
                    );
                    p.galley(pill.center() - g.size() / 2., g, t.c.text_muted);
                    right = pill.left() - 8.;
                }
                let title = truncated(
                    ui,
                    &summary,
                    sans(12.5, Weight::Regular),
                    t.c.text_primary,
                    right - summary_x,
                );
                p.galley(
                    pos2(summary_x, top_y - title.size().y / 2.),
                    title,
                    t.c.text_primary,
                );
                let author = truncated(
                    ui,
                    &format!("{meta} · {when}"),
                    sans(Type::Meta.size(), Weight::Regular),
                    t.c.text_dim,
                    rect.width() - 24.,
                );
                p.galley(
                    pos2(x, rect.top() + 38.4 - author.size().y / 2.),
                    author,
                    t.c.text_dim,
                );
                super::widgets::name(
                    &resp,
                    &format!(
                        "{}: {summary}. {meta} · {when}",
                        crate::i18n::tf("documents", "review.version", &[("n", &v.number)]),
                    ),
                );
                resp.on_hover_text(summary);
            }
            Frame::NONE.inner_margin(12).show(ui, |ui| {
                note(ui, t, crate::i18n::t("documents", "review.rail_hint"));
            });
        });
    if let Some((number, compare)) = pick {
        act(s, DocsAction::ReviewVersion { number, compare });
    }
}

/// The bar over the reader: which version, or which two, are on screen.
fn center_bar(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, r: &Reader, shown: u32) {
    let text = match r.diff_base().filter(|_| r.show_diff) {
        Some(from) => crate::i18n::tf(
            "documents",
            "review.comparing",
            &[("from", &from), ("to", &shown)],
        ),
        None => crate::i18n::tf("documents", "review.showing", &[("n", &shown)]),
    };
    let height = if r.show_diff { 45. } else { 35.6 };
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let font = mono(Type::Caption.size(), Weight::Regular);
    if !r.show_diff {
        ui.painter().text(
            pos2(bar.left() + 16., bar.center().y),
            egui::Align2::LEFT_CENTER,
            text,
            font,
            t.c.text_dim,
        );
    } else {
        // The mode switch, then the totals and the range at the far edge.
        let mut row = child(ui, bar.shrink2(vec2(16., 8.)), "compare-bar");
        let row_end = row
            .with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                super::diff::modes(ui, s, t, &Target::Library, r);
                ui.min_rect().right()
            })
            .inner;
        // Both break over two lines when the column is too narrow for them beside
        // the switch.
        let totals = r.diff.data.as_deref().filter(|_| !r.side_by_side).map(|d| {
            (
                format!("+{}", d.stats.added),
                format!("\u{2212}{}", d.stats.removed),
            )
        });
        let measure = |ui: &Ui, s: &str| {
            ui.painter()
                .layout_no_wrap(s.to_owned(), font.clone(), t.c.text_dim)
                .size()
                .x
        };
        let need = measure(ui, &text)
            + totals
                .as_ref()
                .map_or(0., |(a, b)| measure(ui, a) + measure(ui, b) + 7. + 12.);
        let stacked = row_end + 12. + need > bar.right() - 16.;
        let text = match text.split_once(' ').filter(|_| stacked) {
            Some((head, tail)) => format!("{head}\n{tail}"),
            None => text,
        };
        let range = ui
            .painter()
            .layout_no_wrap(text, font.clone(), t.c.text_dim);
        let at = pos2(
            bar.right() - 16. - range.size().x,
            bar.center().y - range.size().y / 2.,
        );
        ui.painter().galley(at, range, t.c.text_dim);
        if let Some((added, removed)) = totals {
            let y = if stacked { 8. } else { 0. };
            let mut right = at.x - 12.;
            let end = ui.painter().text(
                pos2(right, bar.center().y + y),
                egui::Align2::RIGHT_CENTER,
                removed,
                font.clone(),
                t.c.diff_removed_text,
            );
            if !stacked {
                right = end.left() - 7.;
            }
            ui.painter().text(
                pos2(right, bar.center().y - y),
                egui::Align2::RIGHT_CENTER,
                added,
                font,
                t.c.diff_added_text,
            );
        }
    }
    ui.painter().hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );
}

/// Panel label: muted caption, 8px more above all but the first.
fn heading(ui: &mut Ui, t: &ThemeTokens, title: &str, first: bool) {
    if !first {
        ui.add_space(8.);
    }
    ui.add(egui::Label::new(
        egui::RichText::new(title)
            .font(sans(Type::Caption.size(), Weight::Medium))
            .line_height(Some(Type::Caption.line_height()))
            .color(t.c.text_muted),
    ));
}

/// A full-width `Button size="sm"` of the panel's action column.
fn wide_button(ui: &mut Ui, t: &ThemeTokens, title: &str, enabled: bool) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 26.), sense);
    let alpha = if enabled { 1.0 } else { 0.5 };
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.md),
        t.c.surface_raised.gamma_multiply(alpha),
        Stroke::new(1.0, t.c.border_subtle.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    if enabled && resp.hovered() {
        p.rect_filled(rect.shrink(1.), radius(t.radii.md - 1.), t.c.hover_bg);
    }
    paint_edge_highlight(
        p,
        rect,
        t.radii.md,
        t.c.edge_highlight.gamma_multiply(alpha),
    );
    let g = truncated(
        ui,
        title,
        sans(Type::Caption.size(), Weight::Medium),
        t.c.text_primary.gamma_multiply(alpha),
        rect.width() - 16.,
    );
    ui.painter().galley(
        rect.center() - g.size() / 2.,
        g,
        t.c.text_primary.gamma_multiply(alpha),
    );
    if resp.has_focus() {
        paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    if enabled {
        resp.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        resp
    }
}

/// A note under a control: 12px of padding around meta text.
fn padded_note(ui: &mut Ui, t: &ThemeTokens, msg: impl Into<String>) {
    Frame::NONE.inner_margin(12).show(ui, |ui| note(ui, t, msg));
}

fn note(ui: &mut Ui, t: &ThemeTokens, msg: impl Into<String>) {
    let msg = egui::RichText::new(msg.into())
        .font(sans(Type::Meta.size(), Weight::Regular))
        .line_height(Some(Type::Meta.line_height()))
        .color(t.c.text_dim);
    ui.add(egui::Label::new(msg).wrap());
}

fn chat_target<'a>(
    s: &AppState,
    v: &'a DocumentVersion,
) -> Result<(&'a str, &'a str), &'static str> {
    match v.source {
        DocumentSource::Restore => {
            return Err(crate::i18n::t("documents", "review.chat_none_restore"));
        }
        DocumentSource::Cli => return Err(crate::i18n::t("documents", "review.chat_none_cli")),
        DocumentSource::Mcp => {}
    }
    let ws = v
        .author
        .workspace_id
        .as_deref()
        .ok_or(crate::i18n::t("documents", "review.chat_none"))?;
    let cs = v
        .author
        .chat_session_id
        .as_deref()
        .ok_or(crate::i18n::t("documents", "review.chat_none"))?;
    if !s.active_workspaces().any(|w| w.id == ws) {
        let gone = !s.workspaces.iter().any(|w| w.id == ws);
        return Err(if gone {
            crate::i18n::t("documents", "review.chat_workspace_gone")
        } else {
            crate::i18n::t("documents", "review.chat_workspace_archived")
        });
    }
    // A workspace always has a chat, so an empty list is still loading.
    if s.sessions.get(ws).is_none_or(Vec::is_empty) {
        return Err(crate::i18n::t("documents", "review.chat_checking"));
    }
    let chat = s
        .sessions
        .get(ws)
        .and_then(|rows| rows.iter().find(|c| c.id == cs && c.workspace_id == ws))
        .ok_or(crate::i18n::t("documents", "review.chat_session_gone"))?;
    if chat.archived_at.is_some() {
        return Err(crate::i18n::t("documents", "review.chat_session_archived"));
    }
    Ok((ws, cs))
}

fn details(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, r: &Reader, o: &Opened, narrow: bool) {
    let doc = &o.document;
    let v = &o.content.version;
    ScrollArea::vertical()
        .id_salt(("provenance", &doc.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE.inner_margin(16).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                if narrow
                    && Button::ghost("Back to document")
                        .icon("arrow-left")
                        .small()
                        .show(ui, t)
                        .clicked()
                {
                    set_details(ui, &doc.id, false);
                }
                heading(ui, t, crate::i18n::t("documents", "review.made_in"), true);
                if let Some(n) = v.restored_from {
                    note(
                        ui,
                        t,
                        crate::i18n::tf("documents", "review.restored_by_you", &[("n", &n)]),
                    );
                } else {
                    let chat = v.author.chat_session_id.as_ref().map(|_| {
                        match v.author.harness.as_deref() {
                            Some(h) => crate::i18n::tf(
                                "documents",
                                "review.session",
                                &[("harness", &model::harness_label(h))],
                            ),
                            None => crate::i18n::t("documents", "review.session_plain").to_owned(),
                        }
                    });
                    ui.scope(|ui| {
                        ui.spacing_mut().item_spacing = vec2(8., 4.);
                        ui.spacing_mut().interact_size.y = 20.;
                        for (glyph, name) in [
                            ("repository", v.author.repository_name.clone()),
                            ("branch", v.author.workspace_name.clone()),
                            ("chat", chat),
                        ] {
                            if let Some(name) = name {
                                ui.horizontal(|ui| {
                                    crate::ui::icons::icon(ui, glyph, 14., t.c.text_primary);
                                    ui.add(
                                        egui::Label::new(text(name, Type::Body, t.c.text_primary))
                                            .wrap(),
                                    );
                                });
                            }
                        }
                    });
                }
                if let Some(ws) = v.author.workspace_id.as_deref()
                    && s.active_workspaces().any(|w| w.id == ws)
                {
                    s.ensure_workspace_loaded(ws);
                }
                let dest = chat_target(s, v);
                if Button::new(crate::i18n::t("documents", "review.open_chat"))
                    .small()
                    .enabled(dest.is_ok())
                    .show(ui, t)
                    .clicked()
                    && let Ok((ws, cs)) = dest
                {
                    s.act(Action::SelectWorkspace(ws.to_string()));
                    s.act(Action::SelectSession {
                        workspace_id: ws.to_string(),
                        chat_session_id: cs.to_string(),
                    });
                }
                if let Err(why) = dest {
                    ui.spacing_mut().item_spacing.y = 0.;
                    padded_note(ui, t, why);
                    ui.spacing_mut().item_spacing.y = 8.;
                }
                heading(ui, t, crate::i18n::t("documents", "review.tags"), false);
                ui.add_enabled_ui(!r.opened.loading, |ui| tags(ui, s, t, doc));
                heading(ui, t, crate::i18n::t("documents", "review.loads"), false);
                if v.hosts.is_empty() {
                    note(ui, t, crate::i18n::t("documents", "review.loads_none"));
                }
                for h in &v.hosts {
                    note(ui, t, h);
                }
                heading(ui, t, crate::i18n::t("documents", "review.size"), false);
                let size = if v.byte_size < 1024 {
                    format!("{} B", v.byte_size)
                } else if v.byte_size < 1024 * 1024 {
                    format!("{} KB", (v.byte_size as f64 / 1024.).round())
                } else {
                    format!("{:.1} MB", v.byte_size as f64 / (1024. * 1024.))
                };
                label(
                    ui,
                    text_font(
                        crate::i18n::tf(
                            "documents",
                            "review.size_value",
                            &[
                                ("size", &size),
                                (
                                    "words",
                                    &crate::i18n::tf(
                                        "documents",
                                        "review.words",
                                        &[("count", &v.word_count)],
                                    ),
                                ),
                            ],
                        ),
                        mono(Type::Meta.size(), Weight::Regular),
                        t.c.text_dim,
                    ),
                );
                ui.add_space(12.);
                let can_restore = v.number < doc.current_version;
                let pending = s.documents.restoring.contains(&doc.id);
                if wide_button(
                    ui,
                    t,
                    &restore_label(pending, v.number, doc.current_version + 1),
                    can_restore && !pending,
                )
                .clicked()
                {
                    restore(s, doc, v.number, r.opened.request);
                }
                if !can_restore {
                    padded_note(
                        ui,
                        t,
                        crate::i18n::tf(
                            "documents",
                            "review.restore_is_current",
                            &[("n", &v.number)],
                        ),
                    );
                }
                if wide_button(ui, t, crate::i18n::t("documents", "review.export"), true).clicked()
                {
                    act(
                        s,
                        DocsAction::Export {
                            id: doc.id.clone(),
                            number: v.number,
                        },
                    );
                }
                let browse = crate::i18n::t("documents", "review.open_in_browser");
                if wide_button(ui, t, browse, true).clicked() {
                    act(
                        s,
                        DocsAction::OpenInBrowser {
                            id: doc.id.clone(),
                            number: Some(v.number),
                        },
                    );
                }
                let archive = if doc.archived {
                    crate::i18n::t("documents", "review.unarchive")
                } else {
                    crate::i18n::t("documents", "review.archive")
                };
                if wide_button(ui, t, archive, true).clicked() {
                    act(
                        s,
                        DocsAction::SetArchived {
                            id: doc.id.clone(),
                            archived: !doc.archived,
                        },
                    );
                }
            });
        });
}

fn tags(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, doc: &Document) {
    let id = ui.make_persistent_id(("add-tag", &doc.id));
    let mut draft = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
    let mut update = None;
    if doc.tags.is_empty() {
        note(ui, t, crate::i18n::t("documents", "review.tags_none"));
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(4., 4.);
            ui.spacing_mut().interact_size.y = 18.;
            for (index, tag) in doc.tags.iter().enumerate() {
                let g = truncated(
                    ui,
                    tag,
                    sans(Type::Meta.size(), Weight::Regular),
                    t.c.text_muted,
                    ui.max_rect().width() - 30.,
                );
                let (pill, resp) =
                    ui.allocate_exact_size(vec2(g.size().x + 30., 18.), Sense::click());
                let ink = if resp.hovered() {
                    t.c.text_primary
                } else {
                    t.c.text_muted
                };
                ui.painter().rect_stroke(
                    pill,
                    radius(999.),
                    Stroke::new(1.0, t.c.border_subtle),
                    StrokeKind::Inside,
                );
                let at = pos2(pill.left() + 9., pill.center().y - g.size().y / 2.);
                ui.painter().galley(at, g, t.c.text_muted);
                crate::ui::icons::paint(
                    ui.painter(),
                    Rect::from_center_size(
                        pos2(pill.right() - 13., pill.center().y),
                        vec2(12., 12.),
                    ),
                    "close",
                    ink,
                );
                if resp.has_focus() {
                    paint_focus_ring(ui.painter(), pill, 9., t);
                }
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .on_hover_text(crate::i18n::tf(
                        "documents",
                        "review.tag_remove",
                        &[("tag", &(tag))],
                    ))
                    .clicked()
                {
                    let mut tags = doc.tags.clone();
                    tags.remove(index);
                    update = Some(tags);
                }
            }
        });
    }
    let mut add = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.;
        ui.spacing_mut().item_spacing.x = 4.;
        // Tag input: meta text in a 28px box.
        let width = (ui.available_width() - 48.).max(40.);
        let (rect, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
        let focused = ui.memory(|m| m.has_focus(id));
        ui.painter().rect(
            rect,
            radius(t.radii.sm),
            t.c.surface_raised,
            Stroke::new(
                1.0,
                if focused {
                    t.c.focus_ring
                } else {
                    t.c.border_subtle
                },
            ),
            StrokeKind::Inside,
        );
        let mut field = child(ui, rect.shrink2(vec2(9., 0.)), "tag-input");
        let resp = field.add_sized(
            field.max_rect().size(),
            egui::TextEdit::singleline(&mut draft)
                .id(id)
                .margin(egui::Margin::ZERO)
                .frame(Frame::NONE)
                .font(sans(Type::Meta.size(), Weight::Regular))
                .align(egui::Align2::LEFT_CENTER)
                .text_color(t.c.text_primary)
                .hint_text(text(
                    crate::i18n::t("documents", "review.tag_add_placeholder"),
                    Type::Caption,
                    t.c.text_faint,
                )),
        );
        let add_label = crate::i18n::t("documents", "review.tag_add_label");
        super::widgets::name(&resp, add_label);
        let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        add = Button::new(crate::i18n::t("documents", "review.tag_add"))
            .small()
            .enabled(!draft.trim().is_empty())
            .show(ui, t)
            .clicked()
            || enter;
    });
    if !draft.trim().is_empty() {
        let mut next = doc.tags.clone();
        next.push(draft.clone());
        match claudette::documents::rules::tags(&next) {
            Err(_) => note(
                ui,
                t,
                crate::i18n::tf(
                    "documents",
                    "review.tag_too_long",
                    &[("max", &claudette::documents::rules::MAX_TAG_CHARS)],
                ),
            ),
            Ok(ref tags) if tags.len() == doc.tags.len() => note(
                ui,
                t,
                crate::i18n::tf("documents", "review.tag_exists", &[("tag", &draft.trim())]),
            ),
            Ok(tags) if add => {
                update = Some(tags);
                draft.clear();
            }
            _ => {}
        }
    }
    if let Some(tags) = update {
        act(
            s,
            DocsAction::SetTags {
                id: doc.id.clone(),
                previous: doc.tags.clone(),
                tags,
            },
        );
    }
    ui.data_mut(|d| d.insert_temp(id, draft));
}

#[cfg(test)]
mod wording_tests {
    use super::*;

    #[test]
    fn a_version_with_no_chat_says_why_in_the_reviews_words() {
        let mut v: DocumentVersion = serde_json::from_value(serde_json::json!({
            "id": "v", "document_id": "d", "number": 1, "source": "cli",
            "restored_from": null, "change_summary": null, "byte_size": 0,
            "word_count": 0, "hosts": [], "warnings": [], "created_at": "",
            "author": {
                "harness": null, "repository_id": null, "repository_name": null,
                "workspace_id": null, "workspace_name": null,
                "chat_session_id": null, "chat_message_id": null
            }
        }))
        .unwrap();
        let s = AppState::default();
        assert_eq!(
            chat_target(&s, &v),
            Err("This version was published from the command line, not from a chat.")
        );
        v.source = DocumentSource::Restore;
        assert_eq!(
            chat_target(&s, &v),
            Err("This version was restored by you, so it was not made in a chat.")
        );
    }

    #[test]
    fn a_pending_restore_says_so() {
        assert_eq!(restore_label(true, 1, 3), "Restoring…");
        assert_ne!(restore_label(false, 1, 3), restore_label(true, 1, 3));
    }
}
