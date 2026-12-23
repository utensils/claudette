//! The Documents library: a 54px header with the
//! title and counts, the Documents | Decisions switcher, the search box and
//! the library filters with status counts, then the grid or list of
//! cards. A card opens the document in the library's full view.

use egui::{
    Color32, Frame, Id, Margin, Rect, ScrollArea, Sense, Stroke, StrokeKind, UiBuilder, pos2, vec2,
};

use claudette::model::DocumentSearchHit;

use crate::documents_state::{DocsAction, LibraryLayout, LibraryTab, Target};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::panel_header::drag_region;
use crate::ui::primitives::{
    Button, label, paint_edge_highlight, radius, text, text_font, truncated,
};
use crate::views::Cx;
use crate::views::dashboard::{segmented_sm, text_width};

use super::model::{self, GRID_GAP_PX, MIN_CARD_PX};
use super::widgets::{filter_chip, status_chip};

fn act(s: &mut AppState, a: DocsAction) {
    s.act(Action::Documents(a));
}

pub fn show(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx) {
    crate::documents_state::tick(s);
    if s.documents.reader.is_some() {
        super::pane::show(ui, s, cx, Target::Library);
        return;
    }
    let t = cx.t;
    let lib = s.documents.library.data.as_deref();
    let total = lib.map_or(0, |l| l.total);
    let pinned = lib.map_or(0, |l| l.facets.pinned_count);
    ui.spacing_mut().item_spacing.y = 0.;
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), 50.), Sense::hover());
    drag_region(ui, bar, Id::unique("documents-drag"));
    let left = cx.chrome.left_padding(t).max(24.);
    let frame = Rect::from_min_max(bar.min + vec2(left, 4.), bar.max - vec2(24., 0.));
    let mut head = ui.new_child(
        UiBuilder::new()
            .max_rect(frame)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    head.spacing_mut().item_spacing.x = 12.;
    label(
        &mut head,
        text_font(
            crate::i18n::t("documents", "sidebar_entry"),
            sans(Type::Title.size(), Weight::SemiBold),
            t.c.text_primary,
        ),
    );
    label(
        &mut head,
        text_font(
            format!(
                "{} · {}",
                crate::i18n::tf("documents", "count", &[("count", &total)]),
                crate::i18n::tf("documents", "library.pinned_count", &[("count", &pinned)]),
            ),
            mono(Type::Caption.size(), Weight::Regular),
            t.c.text_dim,
        ),
    );
    Frame::NONE
        .inner_margin(Margin::symmetric(24, 0))
        .show(ui, |ui| {
            let mut tab = s.documents.tab;
            if segmented_sm(
                ui,
                t,
                &mut tab,
                &[
                    (
                        LibraryTab::Documents,
                        crate::i18n::t("documents", "sidebar_entry"),
                    ),
                    (
                        LibraryTab::Decisions,
                        crate::i18n::t("documents", "decisions.tab_decisions"),
                    ),
                ],
            )
            .changed()
            {
                act(s, DocsAction::SetTab(tab));
            }
        });
    match s.documents.tab {
        LibraryTab::Decisions => super::decisions::show(ui, s, cx),
        LibraryTab::Documents => {
            filters(ui, s, t);
            body(ui, s, t);
        }
    }
}

fn label_sort(ui: &mut egui::Ui, t: &ThemeTokens, recent: bool) {
    let sort = if recent {
        crate::i18n::t("documents", "library.sort_recent")
    } else {
        crate::i18n::t("documents", "library.sort_relevance")
    };
    label(ui, text_font(sort, Type::Caption.font(), t.c.text_muted));
}

fn filters(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    Frame::NONE
        .inner_margin(Margin {
            left: 24,
            right: 24,
            top: 12,
            bottom: 16,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // A wrapped row of selects is 24px; the search and sort rows 28.
            // Top-aligned, so a tall row does not heighten the ones below.
            ui.spacing_mut().interact_size.y = 24.;
            let rows = egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true);
            let width = ui.available_width();
            ui.allocate_ui_with_layout(vec2(width, 28.), rows, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                let before = s.documents.query.query.clone();
                let id = Id::unique("documents-search");
                let width = ui.max_rect().width().min(320.);
                let (rect, _) = ui.allocate_exact_size(vec2(width, 28.), Sense::hover());
                let focus = ui.memory(|m| m.has_focus(id));
                ui.painter().rect(
                    rect,
                    radius(t.radii.md),
                    t.c.chat_input_bg,
                    Stroke::new(1., if focus { t.c.text_dim } else { t.c.divider }),
                    StrokeKind::Inside,
                );
                let mut search = ui.new_child(
                    UiBuilder::new()
                        .max_rect(rect.shrink2(vec2(12., 0.)))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                search.spacing_mut().item_spacing.x = 8.;
                crate::ui::icons::icon(&mut search, "search", 14., t.c.text_dim);
                let field = search.add(
                    egui::TextEdit::singleline(&mut s.documents.query.query)
                        .id(id)
                        .margin(Margin::ZERO)
                        .frame(Frame::NONE)
                        .font(Type::Body.font())
                        .text_color(t.c.text_primary)
                        .desired_width(search.available_width())
                        .hint_text(text(
                            crate::i18n::t("documents", "library.search_placeholder"),
                            Type::Body,
                            t.c.text_faint,
                        )),
                );
                let label = crate::i18n::t("documents", "library.search_label");
                super::widgets::name(&field, label);
                if s.documents.query.query != before {
                    act(s, DocsAction::Refresh);
                }
                super::filters::show(ui, s, t);
                // The chips are centred on the sort controls beside them.
                ui.spacing_mut().interact_size.y = 28.;
                let q = &s.documents.query;
                let (pinned_only, archived) = (q.pinned_only, q.archived);
                if filter_chip(
                    ui,
                    t,
                    crate::i18n::t("documents", "library.filter_pinned"),
                    None,
                    None,
                    pinned_only,
                )
                .clicked()
                {
                    act(s, DocsAction::TogglePinnedOnly);
                }
                if filter_chip(
                    ui,
                    t,
                    crate::i18n::t("documents", "library.filter_archived"),
                    None,
                    None,
                    archived,
                )
                .clicked()
                {
                    act(s, DocsAction::ToggleArchived);
                }
                if s.documents.filtered()
                    && Button::ghost(crate::i18n::t("documents", "library.clear_filters"))
                        .small()
                        .show(ui, t)
                        .clicked()
                {
                    act(s, DocsAction::ClearFilters);
                }
                // Keep sort and both layout controls together when the bar wraps.
                let sort_visible = ui.max_rect().width() > 444.;
                let trailing_width = if sort_visible { 197. } else { 68. };
                let free = ui.available_size_before_wrap().x;
                if free >= trailing_width {
                    ui.add_space(free - trailing_width);
                } else {
                    ui.end_row();
                    ui.add_space((ui.max_rect().width() - trailing_width).max(0.0));
                }
                ui.allocate_ui_with_layout(
                    vec2(trailing_width, 28.0),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 4.;
                        if sort_visible {
                            crate::ui::icons::icon(ui, "sort", 14., t.c.text_dim);
                            label_sort(ui, t, s.documents.query.query.trim().is_empty());
                        }
                        ui.add_space(8.);
                        layout_switch(ui, s, t);
                    },
                );
            });
        });
    crate::ui::primitives::divider(ui, t.c.border_subtle);
}

/// The grid and list icons as one `SegmentedControl size="sm"`.
fn layout_switch(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(68., 28.), Sense::hover());
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        t.c.sidebar_bg,
        Stroke::new(1., t.c.border_subtle),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 3.;
    for (layout, glyph, hint) in [
        (
            LibraryLayout::Grid,
            "dashboard",
            crate::i18n::t("documents", "library.view_grid"),
        ),
        (
            LibraryLayout::List,
            "lines",
            crate::i18n::t("documents", "library.view_list"),
        ),
    ] {
        let at = Rect::from_min_size(pos2(x, rect.top() + 3.), vec2(30., 22.));
        let id = Id::unique(("library-layout", glyph));
        let on = s.documents.layout == layout;
        let resp = ui.interact(at, id, crate::ui::roving::sense(ui, id, on));
        if on {
            ui.painter()
                .rect_filled(at, radius(t.radii.sm), t.c.surface_raised);
            paint_edge_highlight(ui.painter(), at, t.radii.sm, t.c.edge_highlight);
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(at, radius(t.radii.sm), t.c.hover_bg);
        }
        let ink = if on || resp.hovered() {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        crate::ui::icons::paint(
            ui.painter(),
            Rect::from_center_size(at.center(), vec2(14., 14.)),
            glyph,
            ink,
        );
        if resp.has_focus() {
            crate::ui::primitives::paint_focus_ring(ui.painter(), at, t.radii.sm, t);
        }
        use crate::ui::chrome::ControlHint;
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .control_hint(hint);
        if resp.clicked() {
            act(s, DocsAction::SetLayout(layout));
        }
        x = at.right() + 2.;
    }
    let ids = ["dashboard", "lines"].map(|glyph| Id::unique(("library-layout", glyph)));
    if let Some(next) = crate::ui::roving::arrows(ui, &ids) {
        act(
            s,
            DocsAction::SetLayout([LibraryLayout::Grid, LibraryLayout::List][next]),
        );
    }
}

fn body(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    ScrollArea::vertical()
        .id_salt("documents-library")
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
                    let lib = s.documents.library.data.clone();
                    if let Some(e) = &s.documents.library.error {
                        label(
                            ui,
                            text(
                                crate::i18n::tf(
                                    "documents",
                                    "library.load_failed",
                                    &[("message", &(e))],
                                ),
                                Type::Body,
                                t.c.accent_error,
                            ),
                        );
                        ui.add_space(12.0);
                    }
                    let Some(lib) = lib else {
                        if s.documents.library.loading {
                            crate::ui::primitives::loading_label(
                                ui,
                                t,
                                "Loading documents",
                                std::time::Instant::now(),
                            );
                        }
                        return;
                    };
                    if lib.hits.is_empty() {
                        empty(ui, s, t);
                        return;
                    }
                    let shown = lib.hits.len() as u64;
                    if s.documents.filtered() || lib.count > shown {
                        let note = if lib.count > shown {
                            crate::i18n::tf(
                                "documents",
                                "library.showing_first",
                                &[("shown", &(shown)), ("count", &(lib.count))],
                            )
                        } else {
                            crate::i18n::tf(
                                "documents",
                                "library.matches",
                                &[("count", &lib.count)],
                            )
                        };
                        label(ui, text(note, Type::Caption, t.c.text_dim));
                        ui.add_space(12.0);
                    }
                    let cols = if s.documents.layout == LibraryLayout::Grid {
                        model::grid_columns(ui.available_width(), MIN_CARD_PX, GRID_GAP_PX)
                    } else {
                        1
                    };
                    navigate(ui, s, &lib.hits, cols);
                    match s.documents.layout {
                        LibraryLayout::Grid => grid(ui, s, t, &lib.hits),
                        LibraryLayout::List => {
                            for hit in &lib.hits {
                                let w = ui.available_width();
                                let text_w = if w >= 410. {
                                    w - 34. - 128. - 48.
                                } else {
                                    w - 26.
                                };
                                let text_h = text_height(ui, t, hit, text_w);
                                card(ui, s, t, hit, w, true, text_h);
                                ui.add_space(8.0);
                            }
                        }
                    }
                });
        });
}

fn empty(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    let filtered = s.documents.filtered();
    ui.add_space(64.0);
    ui.vertical_centered(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        let (title, body) = if filtered {
            (
                crate::i18n::t("documents", "library.no_results_title"),
                crate::i18n::t("documents", "library.no_results_body"),
            )
        } else {
            (
                crate::i18n::t("documents", "library.empty_title"),
                crate::i18n::t("documents", "library.empty_body"),
            )
        };
        label(ui, text(title, Type::Title, t.c.text_primary));
        let w = ui.available_width().clamp(1., 420.);
        ui.allocate_ui_with_layout(
            vec2(w, 0.),
            egui::Layout::top_down(egui::Align::Center),
            |ui| {
                ui.set_width(w);
                ui.add(
                    egui::Label::new(text(body, Type::Body, t.c.text_muted))
                        .wrap()
                        .halign(egui::Align::Center),
                );
            },
        );
        if filtered
            && Button::new(crate::i18n::t("documents", "library.clear_filters"))
                .small()
                .show(ui, t)
                .clicked()
        {
            act(s, DocsAction::ClearFilters);
        }
    });
}

fn grid(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens, hits: &[DocumentSearchHit]) {
    let width = ui.available_width();
    let cols = model::grid_columns(width, MIN_CARD_PX, GRID_GAP_PX);
    let card_w = (width - GRID_GAP_PX * (cols as f32 - 1.0)) / cols as f32;
    for chunk in hits.chunks(cols) {
        // A grid row is as tall as its tallest card.
        let text_h = chunk
            .iter()
            .map(|hit| text_height(ui, t, hit, card_w - 26.))
            .fold(0., f32::max);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = GRID_GAP_PX;
            for hit in chunk {
                card(ui, s, t, hit, card_w, false, text_h);
            }
        });
        ui.add_space(GRID_GAP_PX);
    }
}

/// A grid card's text column: the title, up to two lines under it and the
/// meta row, 4px apart.
fn text_height(ui: &egui::Ui, t: &ThemeTokens, hit: &DocumentSearchHit, width: f32) -> f32 {
    let job = snippet_job(hit, t, width);
    let lines = if job.text.is_empty() {
        0.
    } else {
        4. + ui.fonts_mut(|f| f.layout_job(job)).size().y.round()
    };
    20. + lines + 4. + 24.
}

/// One document as a grid card or a list row.
fn card(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    hit: &DocumentSearchHit,
    w: f32,
    list: bool,
    text_h: f32,
) {
    let doc = &hit.document;
    let beside = list && w >= 410.;
    let thumb_w = if beside {
        112.
    } else if list {
        0.
    } else {
        (w - 26.).max(1.)
    };
    let thumb_h = (thumb_w * 5. / 8.).round();
    // A row is as tall as its thumbnail or its text, whichever is taller.
    let h = if list {
        text_h.max(thumb_h) + 26.
    } else {
        thumb_h + text_h + 38.
    };
    let (_, rect) = ui.allocate_space(vec2(w, h));
    let id = card_focus(&doc.id);
    let resp = ui
        .interact(rect, id, Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.has_focus() {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    vertical_arrows: true,
                    horizontal_arrows: true,
                    ..Default::default()
                },
            )
        });
        if resp.gained_focus() {
            resp.scroll_to_me(None);
        }
    }
    if !ui.is_rect_visible(rect) {
        return;
    }
    let fill = if resp.hovered() {
        crate::ui::primitives::lerp_color(t.c.surface_raised, t.c.text_primary, 0.06)
    } else {
        t.c.surface_raised
    };
    let p = ui.painter();
    p.rect(
        rect,
        radius(t.radii.lg),
        fill,
        Stroke::new(1.0, t.c.border_subtle),
        StrokeKind::Inside,
    );
    paint_edge_highlight(p, rect, t.radii.lg, t.c.edge_highlight);
    if resp.has_focus() {
        p.rect_stroke(
            rect,
            radius(t.radii.lg),
            Stroke::new(2., t.c.focus_ring),
            StrokeKind::Inside,
        );
    }
    let mut inner = if beside {
        rect.shrink2(vec2(17., 13.))
    } else {
        rect.shrink(13.)
    };
    if thumb_w > 0. {
        let preview = Rect::from_min_size(inner.min, vec2(thumb_w, thumb_h));
        super::thumbnail::paint(ui, s, t, preview, doc);
        if beside {
            inner.set_left(preview.right() + 16.);
            inner.set_right(inner.right() - 48.);
            inner.set_height(text_h);
        } else {
            inner.set_top(preview.bottom() + 12.);
        }
    }
    let mut cu = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    cu.spacing_mut().item_spacing.y = 4.0;
    let dim = doc.archived;
    let title_color = if dim { t.c.text_dim } else { t.c.text_primary };
    let g = truncated(
        &cu,
        &doc.title,
        sans(Type::BodyStrong.size(), Weight::SemiBold),
        title_color,
        inner.width(),
    );
    let (tr, _) = cu.allocate_exact_size(vec2(g.size().x, 20.), Sense::hover());
    cu.painter().galley(
        pos2(tr.left(), tr.center().y - g.size().y / 2.),
        g,
        title_color,
    );
    let job = snippet_job(hit, t, inner.width());
    if !job.text.is_empty() {
        let g = cu.fonts_mut(|f| f.layout_job(job));
        let (r, _) = cu.allocate_exact_size(g.size(), Sense::hover());
        cu.painter().galley(r.min, g, t.c.text_dim);
    }
    // The meta row sits at the bottom (`margin-top: auto`).
    let meta = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 20.0), inner.max);
    let mut mu = ui.new_child(
        UiBuilder::new()
            .max_rect(meta)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    mu.spacing_mut().item_spacing.x = 8.0;
    mu.set_clip_rect(meta.intersect(ui.clip_rect()));
    meta_row(&mut mu, t, hit, meta);

    // Pin and the menu sit above the card's open target.
    let actions = Rect::from_min_size(
        pos2(
            rect.right() - if beside { 71. } else { 68. },
            rect.top() + if list { 13. } else { 17. },
        ),
        vec2(54.0, 24.0),
    );
    let mut au = ui.new_child(
        UiBuilder::new()
            .max_rect(actions)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    au.spacing_mut().item_spacing.x = 2.0;
    let active = ui.rect_contains_pointer(rect) || resp.has_focus();
    let more = if active || au.memory(|m| m.has_focus(au.next_auto_id())) {
        card_action(
            &mut au,
            t,
            "more",
            crate::i18n::t("documents", "library.more"),
            false,
        )
    } else {
        au.allocate_exact_size(vec2(24., 24.), Sense::click()).1
    };
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(180.0);
        let pin = if doc.pinned {
            crate::i18n::t("documents", "library.unpin")
        } else {
            crate::i18n::t("documents", "library.pin")
        };
        if ui.button(pin).clicked() {
            act(
                s,
                DocsAction::SetPinned {
                    id: doc.id.clone(),
                    pinned: !doc.pinned,
                },
            );
        }
        let archive = if doc.archived {
            crate::i18n::t("documents", "library.unarchive")
        } else {
            crate::i18n::t("documents", "library.archive")
        };
        if ui.button(archive).clicked() {
            act(
                s,
                DocsAction::SetArchived {
                    id: doc.id.clone(),
                    archived: !doc.archived,
                },
            );
        }
        if ui
            .button(crate::i18n::t("documents", "library.open_in_browser"))
            .clicked()
        {
            act(
                s,
                DocsAction::OpenInBrowser {
                    id: doc.id.clone(),
                    number: None,
                },
            );
        }
        if s.selected_workspace.is_some() && ui.button("Open beside chat").clicked() {
            act(
                s,
                DocsAction::Open {
                    id: doc.id.clone(),
                    number: None,
                    prefer_pane: true,
                },
            );
        }
    });
    let pin_label = if doc.pinned {
        crate::i18n::t("documents", "library.unpin")
    } else {
        crate::i18n::t("documents", "library.pin")
    };
    let pin = if active || doc.pinned || au.memory(|m| m.has_focus(au.next_auto_id())) {
        card_action(&mut au, t, "pin", pin_label, doc.pinned)
    } else {
        au.allocate_exact_size(vec2(24., 24.), Sense::click()).1
    };
    if pin.clicked() {
        act(
            s,
            DocsAction::SetPinned {
                id: doc.id.clone(),
                pinned: !doc.pinned,
            },
        );
    }
    let over_actions = pin.hovered() || more.hovered() || pin.clicked() || more.clicked();
    if resp.clicked() && !over_actions {
        act(
            s,
            DocsAction::Open {
                id: doc.id.clone(),
                number: None,
                prefer_pane: false,
            },
        );
    }
}

/// The card's meta line, in order. The repository and workspace shrink, then
/// the agent and the age drop out; the version stays at the far edge.
fn meta_row(ui: &mut egui::Ui, t: &ThemeTokens, hit: &DocumentSearchHit, meta: Rect) {
    let doc = &hit.document;
    let font = sans(Type::Meta.size(), Weight::Regular);
    let version = ui.painter().layout_no_wrap(
        crate::i18n::tf(
            "documents",
            "library.version",
            &[("n", &doc.current_version)],
        ),
        mono(Type::Meta.size(), Weight::Regular),
        t.c.text_faint,
    );
    let version_w = version.size().x;
    let provenance = model::provenance_label(&hit.current);
    let mut parts = Vec::new();
    if let Some(h) = &hit.current.harness {
        parts.push(model::harness_label(h));
    }
    let ago = model::time_ago(&doc.updated_at, chrono::Utc::now());
    if !ago.is_empty() {
        parts.push(ago);
    }
    let mut parts: Vec<_> = parts
        .into_iter()
        .map(|part| {
            ui.painter()
                .layout_no_wrap(format!("·\u{2002}{part}"), font.clone(), t.c.text_faint)
        })
        .collect();
    let chip_w = 30. + text_width(ui, model::status_label(doc.status), Type::Caption.font());
    let badge = doc
        .archived
        .then(|| crate::i18n::t("documents", "library.archived_badge"));
    let badge_w = badge.map_or(0., |b| text_width(ui, b, font.clone()) + 18.);
    let icon_w = if provenance.is_empty() { 0. } else { 20. };
    let ends = chip_w + 8. + badge_w + version_w;
    let width = |parts: &[std::sync::Arc<egui::Galley>]| {
        parts.iter().map(|g| g.size().x + 8.).sum::<f32>() + ends
    };
    while !parts.is_empty() && icon_w + width(&parts) > meta.width() {
        parts.remove(0);
    }
    let fixed = width(&parts);
    let painter = ui.painter().clone();
    let mut x = meta.left();
    if !provenance.is_empty() {
        crate::ui::icons::paint(
            &painter,
            Rect::from_center_size(pos2(x + 6., meta.center().y), vec2(12., 12.)),
            "repository",
            t.c.text_faint,
        );
        x += 20.;
        let room = meta.right() - x - fixed - 8.;
        if room >= 10. {
            let g = truncated(ui, &provenance, font.clone(), t.c.text_faint, room);
            let w = g.size().x;
            painter.galley(
                pos2(x, meta.center().y - g.size().y / 2.),
                g,
                t.c.text_faint,
            );
            x += w + 8.;
        }
    }
    for g in parts {
        let w = g.size().x;
        painter.galley(
            pos2(x, meta.center().y - g.size().y / 2.),
            g,
            t.c.text_faint,
        );
        x += w + 8.;
    }
    let mut chip = ui.new_child(
        UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(x, meta.top()), meta.max))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    chip.spacing_mut().item_spacing.x = 8.;
    status_chip(&mut chip, t, doc.status);
    if let Some(badge) = badge {
        label(&mut chip, text_font(badge, Type::Meta.font(), t.c.text_dim));
    }
    let at = pos2(
        (meta.right() - version_w).max(chip.min_rect().right() + 8.),
        meta.center().y - version.size().y / 2.,
    );
    painter.galley(at, version, t.c.text_faint);
}

fn card_focus(id: &str) -> Id {
    Id::unique(("library-card", id))
}

fn move_card(key: egui::Key, i: usize, count: usize, cols: usize) -> Option<usize> {
    use egui::Key::*;
    let last = count.checked_sub(1)?;
    match key {
        ArrowLeft if cols > 1 => Some(i.saturating_sub(1)),
        ArrowRight if cols > 1 => Some((i + 1).min(last)),
        ArrowUp => Some(i.saturating_sub(cols)),
        ArrowDown => Some((i + cols).min(last)),
        Home => Some(0),
        End => Some(last),
        _ => None,
    }
}

fn navigate(ui: &mut egui::Ui, s: &mut AppState, hits: &[DocumentSearchHit], cols: usize) {
    use egui::Key::*;
    if let Some(id) = s.documents.return_card.take() {
        let focus = if hits.iter().any(|h| h.document.id == id) {
            card_focus(&id)
        } else {
            Id::unique("documents-search")
        };
        ui.memory_mut(|m| m.request_focus(focus));
        return;
    }
    let Some(focus) = ui.memory(|m| m.focused()) else {
        return;
    };
    let Some(i) = hits
        .iter()
        .position(|h| card_focus(&h.document.id) == focus)
    else {
        return;
    };
    for key in [ArrowLeft, ArrowRight, ArrowUp, ArrowDown, Home, End] {
        if let Some(j) = move_card(key, i, hits.len(), cols)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key))
        {
            ui.memory_mut(|m| m.request_focus(card_focus(&hits[j].document.id)));
            break;
        }
    }
}

// Match offsets use JavaScript UTF-16 units. Keep ranges on character
// boundaries even when a snippet starts with an emoji or a combining mark.
fn spans(snippet: &claudette::model::SearchSnippet) -> Vec<(&str, bool)> {
    let mut ranges = snippet.ranges.iter().peekable();
    let mut out = Vec::new();
    let (mut start, mut marked, mut units) = (0, false, 0u32);
    for (i, c) in snippet.text.char_indices() {
        while ranges.peek().is_some_and(|r| r.end <= units) {
            ranges.next();
        }
        let active = ranges.peek().is_some_and(|r| r.start <= units);
        if active != marked {
            if start < i {
                out.push((&snippet.text[start..i], marked));
            }
            start = i;
            marked = active;
        }
        units += c.len_utf16() as u32;
    }
    if start < snippet.text.len() {
        out.push((&snippet.text[start..], marked));
    }
    out
}
fn snippet_job(hit: &DocumentSearchHit, t: &ThemeTokens, width: f32) -> egui::text::LayoutJob {
    let font = sans(Type::Caption.size(), Weight::Regular);
    let mut job = egui::text::LayoutJob::default();
    if let Some(sn) = hit.snippet.as_ref().filter(|sn| !sn.text.trim().is_empty()) {
        for (span, marked) in spans(sn) {
            let format = egui::TextFormat {
                font_id: font.clone(),
                color: if marked {
                    t.c.text_primary
                } else {
                    t.c.text_dim
                },
                line_height: Some(16.),
                background: if marked {
                    t.c.text_primary.gamma_multiply(0.18)
                } else {
                    Color32::TRANSPARENT
                },
                ..Default::default()
            };
            job.append(span, 0., format);
        }
    } else {
        job.append(
            &model::clip(&hit.document.description, 240),
            0.,
            egui::TextFormat {
                line_height: Some(16.),
                ..egui::TextFormat::simple(font, t.c.text_dim)
            },
        );
    }
    job.wrap.max_width = width;
    job.wrap.max_rows = 2;
    job.wrap.overflow_character = Some('…');
    job
}

/// A card action: it sits on the page's picture, so it brings its own
/// ground.
fn card_action(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    glyph: &str,
    hint: &str,
    on: bool,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(24., 24.), Sense::click());
    let hovered = resp.hovered();
    let p = ui.painter();
    p.rect_filled(rect, radius(t.radii.sm), t.c.app_bg.gamma_multiply(0.7));
    if hovered {
        p.rect_filled(rect, radius(t.radii.sm), t.c.hover_bg);
    }
    let ink = if on || hovered {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    let icon = Rect::from_center_size(rect.center(), vec2(14., 14.));
    crate::ui::icons::paint(p, icon, glyph, ink);
    if resp.has_focus() {
        p.rect_stroke(
            rect,
            radius(t.radii.sm),
            Stroke::new(2., t.c.focus_ring),
            StrokeKind::Outside,
        );
    }
    use crate::ui::chrome::ControlHint;
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .control_hint(hint)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Key::*;
    #[test]
    fn arrow_keys_follow_the_grid_including_short_rows() {
        assert_eq!(move_card(ArrowRight, 0, 5, 4), Some(1));
        assert_eq!(move_card(ArrowDown, 2, 5, 4), Some(4));
        assert_eq!(move_card(ArrowUp, 2, 5, 4), Some(0));
        assert_eq!(move_card(ArrowRight, 0, 5, 1), None);
        assert_eq!(move_card(End, 0, 5, 1), Some(4));
        assert_eq!(move_card(Home, 3, 5, 1), Some(0));
        assert_eq!(move_card(End, 0, 0, 4), None);
    }
    #[test]
    fn snippet_offsets_after_a_surrogate_pair() {
        let sn = claudette::model::SearchSnippet {
            text: "🔎 café!".into(),
            ranges: vec![claudette::model::MatchRange { start: 3, end: 7 }],
        };
        assert_eq!(
            spans(&sn),
            vec![("🔎 ", false), ("café", true), ("!", false)]
        );
    }
}
