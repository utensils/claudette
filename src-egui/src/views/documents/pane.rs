//! The document reader: docked beside a workspace's chat and the library's full view. One
//! renderer for both, with a header (title, version menu, status menu,
//! Diff / Source / Open in browser / Pin / More, Close or Back), the meta
//! row, banners, and a native body: the HTML preview sections, the line
//! diff between two versions, or the HTML source.
//!
//! "Ask about this": clicking a section selects it, and the footer adds a
//! `<claudette-document-ref>` pill (with the section's text as the quote) to
//! the selected session's composer.

use egui::{Color32, Frame, Margin, Rect, ScrollArea, Sense, Stroke, UiBuilder, pos2, vec2};

use claudette::model::DocumentStatus;

use crate::documents_state::{DocsAction, Reader, Target};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::blocks::{self, BlockHost};
use crate::ui::markdown::{self, Block, Item, parse_inline};
use crate::ui::primitives::{Button, label, radius, text, text_font, truncated};
use crate::views::Cx;

use super::html_preview::{Node, Preview};
use super::model::{self, status_choice, status_label};
use super::review;
use super::widgets::{status_chip_button, version_badge};

pub(super) fn act(s: &mut AppState, a: DocsAction) {
    s.act(Action::Documents(a));
}

/// Set while the docked pane covers the centre (`data-mode="full"`).
fn full_id() -> egui::Id {
    egui::Id::unique("document-pane-full")
}

/// The docked reader where it cannot sit beside the chat.
pub fn show_full(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx) {
    // With the sidebar hidden the header would sit under the window controls.
    if !s.left_open {
        ui.add_space(cx.t.layout.workspace_header_h);
    }
    ui.data_mut(|d| d.insert_temp(full_id(), true));
    show(ui, s, cx, Target::Pane);
    ui.data_mut(|d| d.insert_temp(full_id(), false));
}

/// Draw the reader for `target` into `ui` (it fills the space given).
pub fn show(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx, target: Target) {
    // Take the reader out so its (possibly large) content is borrowed, not
    // cloned, while the rest of the state takes actions.
    let reader = match target {
        Target::Library => s.documents.reader.take(),
        Target::Pane => s.documents.pane.take(),
    };
    if let Some(r) = &reader {
        draw(ui, s, cx, &target, r);
    }
    match target {
        Target::Library => s.documents.reader = reader,
        Target::Pane => s.documents.pane = reader,
    }
}

fn draw(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx, target: &Target, r: &Reader) {
    let t = cx.t;
    let mark = super::links::mark(ui.ctx());
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
    let wide = *target == Target::Library && review::wide(ui.available_width());
    let status_below = header(ui, s, cx, target, r, wide);
    let Some(o) = r.opened.data.as_deref() else {
        ui.add_space(24.0);
        ui.vertical_centered(|ui| match &r.opened.error {
            Some(e) => {
                let library = *target == Target::Library;
                let (message, detail) = super::wording::load_failure(library, e);
                label(ui, text(message, Type::Body, t.c.accent_error));
                if let Some(detail) = detail {
                    ui.add_space(4.0);
                    label(ui, text(detail, Type::Caption, t.c.text_dim));
                }
            }
            None => {
                crate::ui::primitives::loading_label(
                    ui,
                    t,
                    crate::i18n::t("documents", "review.loading"),
                    std::time::Instant::now(),
                );
            }
        });
        return;
    };
    if *target == Target::Library {
        if wide {
            // Page gap, then the columns' top rule.
            ui.add_space(11.0);
            crate::ui::primitives::divider(ui, t.c.border_subtle);
        }
        let mut center = review::columns(ui, s, t, r, o, wide);
        if let Some(mid) = center.as_mut() {
            content(mid, s, t, target, r, o, status_below);
        }
    } else {
        content(ui, s, t, target, r, o, status_below);
    }
    super::links::intercept(ui.ctx(), s, mark);
}

fn content(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    target: &Target,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    status_below: bool,
) {
    let doc = &o.document;
    let shown = o.content.version.number;
    // The pane's header holds "Mark accepted"; the full view's row does.
    meta_row(ui, s, t, o, status_below, *target == Target::Library);
    if shown < doc.current_version {
        let newer = crate::i18n::tf(
            "documents",
            "pane.newer_available",
            &[("version", &(doc.current_version))],
        );
        if let Some(a) = banner(ui, t, &newer, || {
            Some((
                "Show latest",
                DocsAction::SelectVersion {
                    target: target.clone(),
                    number: doc.current_version,
                },
            ))
        }) {
            act(s, a);
        }
    }
    let preview = r.preview.as_ref().map(|(_, p)| p.clone());
    let slot = egui::Id::unique(("document-selection", matches!(target, Target::Pane)));
    let as_written = !r.show_diff && !r.show_source && page(ui, s, t, r, o, slot);
    if as_written {
        let selected = super::selection::reported(ui.ctx(), slot, (&doc.id, shown));
        footer(ui, s, t, r, o, None, (slot, selected));
        return;
    }
    if preview.as_ref().is_some_and(|p| p.interactive)
        && !r.show_diff
        && !r.show_source
        && let Some(a) = banner(
            ui,
            t,
            "This document runs scripts or interactive elements. The native preview shows its static content.",
            || {
                Some((
                    crate::i18n::t("documents", "pane.open_in_browser"),
                    DocsAction::OpenInBrowser {
                        id: doc.id.clone(),
                        number: Some(shown),
                    },
                ))
            },
        )
    {
        act(s, a);
    }

    let body = body_rect(ui);
    let mut body_ui = ui.new_child(UiBuilder::new().max_rect(body));
    ScrollArea::vertical()
        .id_salt(("doc-body", &doc.id, matches!(target, Target::Pane)))
        .auto_shrink([false, false])
        .show(&mut body_ui, |ui| {
            Frame::NONE
                .inner_margin(Margin::symmetric(20, 16))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    if r.show_diff {
                        let barred = *target == Target::Library && review::wide_reader(ui);
                        super::diff::show(ui, s, t, target, r, o, barred);
                    } else if r.show_source {
                        markdown::code_block(ui, t, "html", &o.content.html, ("doc-src", &doc.id));
                    } else if let Some(p) = &preview {
                        body_preview(ui, s, t, target, r, o, p);
                    }
                });
        });
    ui.advance_cursor_after_rect(body);
    let selected = super::selection::track(ui.ctx(), slot, (&doc.id, shown), body);
    footer(ui, s, t, r, o, preview.as_deref(), (slot, selected));
}

/// The space above the footer.
fn body_rect(ui: &egui::Ui) -> Rect {
    let footer_h = 44.0;
    let body_h = (ui.available_height() - footer_h).max(60.0);
    Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), body_h))
}

/// The document as written, in the system's web view. `false` where there is
/// none: the static preview takes over.
fn page(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    slot: egui::Id,
) -> bool {
    use crate::webview::{Look, Note, Shown};
    let body = body_rect(ui);
    let doc = (o.document.id.as_str(), o.content.version.number);
    let look = Look {
        dark: t.dark,
        background: t.c.app_bg,
    };
    let Shown::Live(notes) = crate::webview::show(ui, slot.with("page"), body, doc, look) else {
        return false;
    };
    for note in notes {
        match note {
            Note::Selection(text) => super::selection::report(ui.ctx(), slot, doc, text),
            Note::Link(url) => super::links::confirm(s, &url),
            // Choose needs a composer on screen: the docked pane's chat.
            Note::Choice { id, name, caption } => {
                let chat = r.workspace_id.as_deref();
                if let Some(cs) = chat.and_then(|w| s.active_session_id(w)) {
                    let intent = crate::ui::blocks::BlockIntent::Choose {
                        chat_session_id: cs.to_owned(),
                        document: Some((doc.0.to_owned(), doc.1)),
                        option_id: id,
                        option_name: name,
                        caption,
                    };
                    crate::documents_state::apply_block_intent(s, intent);
                }
            }
        }
    }
    ui.advance_cursor_after_rect(body);
    true
}

/// Which header controls the overflow menu holds for want of a button.
#[derive(Clone, Copy)]
struct MenuExtras {
    compare: bool,
    source_and_browser: bool,
    pin: bool,
}

impl MenuExtras {
    const ALL: Self = Self {
        compare: true,
        source_and_browser: true,
        pin: true,
    };
    const NONE: Self = Self {
        compare: false,
        source_and_browser: false,
        pin: false,
    };
}

#[allow(clippy::too_many_arguments)]
fn more_menu(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    target: &Target,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    wide: bool,
    extras: MenuExtras,
) {
    use crate::ui::primitives::icon_button;
    let (doc, shown) = (&o.document, o.content.version.number);
    let more = icon_button(
        ui,
        t,
        "more",
        crate::i18n::t("documents", "pane.more"),
        false,
    );
    egui::Popup::menu(&more).show(|ui| {
        ui.set_min_width(200.0);
        if *target == Target::Library && !wide && ui.button("Document details…").clicked() {
            review::set_details(ui, &doc.id, true);
        }
        if extras.compare
            && ui
                .add_enabled(
                    o.versions.len() > 1,
                    egui::Button::new(if r.show_diff {
                        "Close comparison"
                    } else {
                        "Compare versions"
                    }),
                )
                .clicked()
        {
            act(s, DocsAction::ToggleDiff(target.clone()));
        }
        if extras.source_and_browser {
            if ui
                .button(if r.show_source {
                    "Show preview"
                } else {
                    crate::i18n::t("documents", "pane.view_source")
                })
                .clicked()
            {
                act(s, DocsAction::ToggleSource(target.clone()));
            }
            if ui
                .button(crate::i18n::t("documents", "pane.open_in_browser"))
                .clicked()
            {
                act(
                    s,
                    DocsAction::OpenInBrowser {
                        id: doc.id.clone(),
                        number: Some(shown),
                    },
                );
            }
        }
        if ui
            .button(crate::i18n::t("documents", "pane.export_html"))
            .clicked()
        {
            act(
                s,
                DocsAction::Export {
                    id: doc.id.clone(),
                    number: shown,
                },
            );
        }
        if extras.pin
            && ui
                .button(if doc.pinned {
                    crate::i18n::t("documents", "pane.unpin")
                } else {
                    crate::i18n::t("documents", "pane.pin")
                })
                .clicked()
        {
            act(
                s,
                DocsAction::SetPinned {
                    id: doc.id.clone(),
                    pinned: !doc.pinned,
                },
            );
        }
        if ui
            .button(if doc.archived {
                crate::i18n::t("documents", "pane.unarchive")
            } else {
                crate::i18n::t("documents", "pane.archive")
            })
            .clicked()
        {
            act(
                s,
                DocsAction::SetArchived {
                    id: doc.id.clone(),
                    archived: !doc.archived,
                },
            );
        }
        let restoring = s.documents.restoring.contains(&doc.id);
        let restore = review::restore_label(restoring, shown, doc.current_version + 1);
        if shown < doc.current_version
            && ui
                .add_enabled(!restoring, egui::Button::new(restore))
                .clicked()
        {
            review::restore(s, doc, shown, r.opened.request);
        }
        if *target == Target::Library
            && s.selected_workspace.is_some()
            && ui.button("Open beside chat").clicked()
        {
            act(s, DocsAction::OpenBesideChat);
        }
        if ui.button("Copy document id").clicked() {
            ui.ctx().copy_text(doc.id.clone());
        }
    });
}

/// The docked pane's header: title, version and status, then the actions,
/// which take a second line where they don't fit beside the title.
fn pane_header(ui: &mut egui::Ui, s: &mut AppState, cx: &Cx, r: &Reader, wide: bool) {
    use crate::ui::primitives::icon_button;
    let t = cx.t;
    let target = &Target::Pane;
    let o = r.opened.data.as_deref();
    let accept = o.filter(|o| model::can_accept(&o.document, o.content.version.number));
    let accept_w = accept.map_or(0.0, |_| {
        let busy = accept.is_some_and(|o| s.documents.accepting.contains(&o.document.id));
        let label_text = super::wording::accept_label(busy);
        ui.painter()
            .layout_no_wrap(
                label_text.to_owned(),
                sans(Type::Caption.size(), Weight::Medium),
                t.c.text_primary,
            )
            .size()
            .x
            + 24.0
    });
    // History, source, browser, overflow and close: 28px with 4px between.
    // The full pane closes from "Back to chat" instead.
    let full = ui.data(|d| d.get_temp::<bool>(full_id())).unwrap_or(false);
    let back_w = if full { 128.0 } else { 0.0 };
    let buttons = if o.is_some() { 5.0 } else { 1.0 } - f32::from(u8::from(full));
    let actions_w = buttons * 32.0 - 4.0 + if accept_w > 0.0 { accept_w + 4.0 } else { 0.0 };
    let (version_w, status_w) = o.map_or((0.0, 0.0), |o| {
        let v = super::widgets::version_label(ui, o.content.version.number)
            .size()
            .x
            + 18.0;
        let st = super::widgets::chip_size(ui, o.document.status, true).1.x;
        (v, st + 8.0)
    });
    let inner_w = ui.available_width() - 24.0;
    // Icon, the title's 8rem minimum and the two chips.
    let wrapped = back_w + 24.0 + 128.0 + version_w + status_w + 8.0 + actions_w > inner_w;
    let h = if wrapped {
        56.0
    } else {
        t.layout.workspace_header_h
    };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, t.c.chat_header_bg);
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let inner = rect.shrink2(vec2(12.0, 0.0));
    let (title_rect, actions_rect) = if wrapped {
        (
            Rect::from_min_size(inner.min, vec2(inner.width(), 22.0)),
            Rect::from_min_size(
                pos2(inner.left(), inner.top() + 27.0),
                vec2(inner.width(), 28.0),
            ),
        )
    } else {
        let split = inner.right() - actions_w;
        (
            Rect::from_min_max(inner.min, pos2(split - 8.0, inner.bottom())),
            Rect::from_min_max(pos2(split, inner.top()), inner.max),
        )
    };
    let mut row = ui.new_child(
        UiBuilder::new()
            .id_salt("pane-title")
            .max_rect(title_rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.0;
    if full
        && Button::ghost(crate::i18n::t("documents", "pane.back"))
            .icon("arrow-left")
            .small()
            .show(&mut row, t)
            .clicked()
    {
        act(s, DocsAction::Close(Target::Pane));
    }
    let back_w = row.min_rect().width() + if full { 8.0 } else { 0.0 };
    crate::ui::icons::icon(&mut row, "docs", 16.0, t.c.text_muted);
    let title = o.map_or(crate::i18n::t("documents", "pane_title"), |o| {
        super::wording::title_or_untitled(&o.document.title)
    });
    let title_w = (title_rect.width() - back_w - 24.0 - version_w - status_w - 8.0).max(1.0);
    let g = truncated(
        &row,
        title,
        sans(Type::Title.size(), Weight::SemiBold),
        t.c.text_primary,
        title_w,
    );
    // The title takes the spare room, so the chips sit at the end of its line.
    let size = vec2(title_w, g.size().y);
    let (tr, resp) = row.allocate_exact_size(size, Sense::hover());
    row.painter().galley(tr.min, g, t.c.text_primary);
    resp.on_hover_text(title);
    if let Some(o) = o {
        let shown = o.content.version.number;
        version_menu(&mut row, s, t, target, o, shown);
        status_menu(&mut row, s, t, &o.document, shown);
    }
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt("pane-actions")
            .max_rect(actions_rect)
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.x = 4.0;
    let close = crate::i18n::t("documents", "pane_close");
    if !full && icon_button(ui, t, "close", close, false).clicked() {
        act(s, DocsAction::Close(Target::Pane));
    }
    let Some(o) = o else {
        return;
    };
    let (doc, shown) = (&o.document, o.content.version.number);
    let extras = MenuExtras {
        compare: true,
        source_and_browser: false,
        pin: true,
    };
    more_menu(ui, s, t, target, r, o, wide, extras);
    let browser = crate::i18n::t("documents", "pane.open_in_browser");
    if icon_button(ui, t, "open-external", browser, false).clicked() {
        act(
            s,
            DocsAction::OpenInBrowser {
                id: doc.id.clone(),
                number: Some(shown),
            },
        );
    }
    let source = crate::i18n::t("documents", "pane.view_source");
    if icon_button(ui, t, "code", source, r.show_source).clicked() {
        act(s, DocsAction::ToggleSource(target.clone()));
    }
    let history = crate::i18n::t("documents", "pane.history");
    if icon_button(ui, t, "history", history, false).clicked() {
        // History button: the library's review view.
        act(
            s,
            DocsAction::Open {
                id: doc.id.clone(),
                number: Some(shown),
                prefer_pane: false,
            },
        );
    }
    if accept.is_some() {
        super::wording::accept_button(ui, s, t, &doc.id, shown);
    }
}

fn header(
    ui: &mut egui::Ui,
    s: &mut AppState,
    cx: &Cx,
    target: &Target,
    r: &Reader,
    wide: bool,
) -> bool {
    if *target == Target::Pane {
        pane_header(ui, s, cx, r, wide);
        return false;
    }
    let t = cx.t;
    let h = t.layout.workspace_header_h;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 0.0, t.c.chat_header_bg);
    p.hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let left_pad = cx.chrome.left_padding(t);
    let inner = Rect::from_min_max(
        pos2(rect.left() + left_pad, rect.top()),
        pos2(rect.right() - 12.0, rect.bottom() - 1.0),
    );
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(inner)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.0;
    let o = r.opened.data.as_deref();
    if *target == Target::Library
        && Button::ghost(crate::i18n::t("documents", "review.back"))
            .icon("arrow-left")
            .small()
            .show(&mut row, t)
            .clicked()
    {
        act(s, DocsAction::Close(Target::Library));
    }
    let size = o
        .map(|o| {
            let v = super::widgets::version_label(&row, o.content.version.number)
                .size()
                .x
                + 10.;
            let st = super::widgets::chip_size(&row, o.document.status, true).1.x;
            (v, st)
        })
        .unwrap_or_default();
    let layout = header_layout(row.available_width(), size, *target == Target::Pane);
    if layout.show_icon {
        crate::ui::icons::icon(&mut row, "docs", 16.0, t.c.text_muted);
    }
    let title_w = layout.title;
    let title = o.map_or(crate::i18n::t("documents", "pane_title"), |o| {
        super::wording::title_or_untitled(&o.document.title)
    });
    let g = truncated(
        &row,
        title,
        sans(Type::Title.size(), Weight::SemiBold),
        t.c.text_primary,
        title_w,
    );
    let (tr, resp) = row.allocate_exact_size(g.size(), Sense::hover());
    row.painter().galley(tr.min, g, t.c.text_primary);
    resp.on_hover_text(title);
    let Some(o) = o else {
        return false;
    };
    let doc = &o.document;
    if *target == Target::Library && doc.archived {
        let badge = crate::i18n::t("documents", "review.archived_badge");
        label(&mut row, text(badge, Type::Caption, t.c.text_dim));
    }
    let shown = o.content.version.number;
    version_menu(&mut row, s, t, target, o, shown);
    if !layout.status_below {
        status_menu(&mut row, s, t, doc, shown);
    }
    row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        use crate::ui::primitives::icon_button;
        match target {
            Target::Pane => {
                if icon_button(
                    ui,
                    t,
                    "close",
                    crate::i18n::t("documents", "pane_close"),
                    false,
                )
                .clicked()
                {
                    act(s, DocsAction::Close(Target::Pane));
                }
            }
            Target::Library => {}
        }
        let menu = if layout.compact {
            MenuExtras::ALL
        } else {
            MenuExtras::NONE
        };
        more_menu(ui, s, t, target, r, o, wide, menu);
        if layout.compact {
            return;
        }
        let pin = if doc.pinned {
            crate::i18n::t("documents", "pane.unpin")
        } else {
            crate::i18n::t("documents", "pane.pin")
        };
        if icon_button(ui, t, "pin", pin, doc.pinned).clicked() {
            act(
                s,
                DocsAction::SetPinned {
                    id: doc.id.clone(),
                    pinned: !doc.pinned,
                },
            );
        }
        if icon_button(
            ui,
            t,
            "open-external",
            crate::i18n::t("documents", "pane.open_in_browser"),
            false,
        )
        .clicked()
        {
            act(
                s,
                DocsAction::OpenInBrowser {
                    id: doc.id.clone(),
                    number: Some(shown),
                },
            );
        }
        if icon_button(
            ui,
            t,
            "code",
            crate::i18n::t("documents", "pane.view_source"),
            r.show_source,
        )
        .clicked()
        {
            act(s, DocsAction::ToggleSource(target.clone()));
        }
        let can_diff = o.versions.len() > 1;
        let tip = if can_diff {
            "Compare versions"
        } else {
            "Only one version"
        };
        let d = icon_button(ui, t, "file-diff", tip, r.show_diff);
        if can_diff && d.clicked() {
            act(s, DocsAction::ToggleDiff(target.clone()));
        }
    });
    layout.status_below
}

#[derive(Debug)]
struct HeaderLayout {
    compact: bool,
    status_below: bool,
    show_icon: bool,
    title: f32,
}

fn header_layout(available: f32, (version, status): (f32, f32), pane: bool) -> HeaderLayout {
    // Fixed slots are 24 px with 4 px between them. Account for each
    // 8 px gap between left-hand widgets before fitting the title.
    let spare = available - version - 16. - 24. - if pane { 28. } else { 0. };
    let with_status = spare - status - 8.;
    let compact = with_status < 24. + 96. + 4. * 28.;
    let status_below = with_status < 58.;
    let room = if status_below { spare } else { with_status } - if compact { 0. } else { 4. * 28. };
    let show_icon = room >= 112.;
    HeaderLayout {
        compact,
        status_below,
        show_icon,
        title: (room - if show_icon { 24. } else { 0. }).max(1.),
    }
}

fn status_menu(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    doc: &claudette::model::Document,
    shown: u32,
) {
    let status_resp = status_chip_button(ui, t, doc.status);
    egui::Popup::menu(&status_resp).show(|ui| {
        ui.set_min_width(200.0);
        for st in DocumentStatus::ALL {
            let allowed = status_choice(doc, shown, st);
            let label_text = if st == DocumentStatus::Accepted {
                crate::i18n::t("documents", "lifecycle.accept")
            } else {
                status_label(st)
            };
            let resp = ui.add_enabled(allowed.is_ok(), egui::Button::new(label_text));
            let resp = match allowed {
                Err(why) => resp.on_disabled_hover_text(why),
                Ok(()) => resp,
            };
            if resp.clicked() {
                act(
                    s,
                    DocsAction::SetStatus {
                        id: doc.id.clone(),
                        status: st,
                        expected_version: shown,
                    },
                );
            }
        }
    });
}

fn version_menu(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    target: &Target,
    o: &crate::backend::documents::Opened,
    shown: u32,
) {
    let resp = version_badge(ui, t, shown)
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::tf(
            "documents",
            "pane.version_menu",
            &[("version", &(shown))],
        ));
    egui::Popup::menu(&resp).show(|ui| {
        ui.set_min_width(220.0);
        label(
            ui,
            text(
                crate::i18n::t("documents", "pane.versions"),
                Type::Caption,
                t.c.text_dim,
            ),
        );
        for v in &o.versions {
            let name = version_item(v.number, o.document.current_version);
            let resp = ui.selectable_label(v.number == shown, name);
            let resp = match &v.change_summary {
                Some(c) => resp.on_hover_text(c),
                None => resp,
            };
            if resp.clicked() && v.number != shown {
                act(
                    s,
                    DocsAction::SelectVersion {
                        target: target.clone(),
                        number: v.number,
                    },
                );
            }
        }
    });
}

fn version_item(number: u32, current: u32) -> String {
    let key = if number == current {
        "pane.version_item_current"
    } else {
        "pane.version_item"
    };
    crate::i18n::tf("documents", key, &[("version", &number)])
}

fn meta_row(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    o: &crate::backend::documents::Opened,
    status_below: bool,
    accept: bool,
) {
    let (doc, shown) = (&o.document, o.content.version.number);
    Frame::NONE
        .inner_margin(Margin::symmetric(20, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                if status_below {
                    status_menu(ui, s, t, doc, shown);
                }
                super::links::meta(ui, s, t, o);
                if accept && model::can_accept(doc, shown) {
                    super::wording::accept_button(ui, s, t, &doc.id, shown);
                }
            });
        });
    crate::ui::primitives::divider(ui, t.c.divider);
}

/// A one-line notice with an optional action; returns the action if clicked.
fn banner(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    message: &str,
    action: impl FnOnce() -> Option<(&'static str, DocsAction)>,
) -> Option<DocsAction> {
    let mut out = None;
    Frame::NONE
        .fill(t.c.accent_info_bg)
        .inner_margin(Margin::symmetric(20, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Icon, then the message wrapped to the pane's width with its
            // action under it: a narrow pane must not clip the explanation.
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                crate::ui::icons::icon(ui, "help", 14.0, t.c.accent_info);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    ui.add(egui::Label::new(text(message, Type::Caption, t.c.text_primary)).wrap());
                    if let Some((label_text, a)) = action()
                        && Button::new(label_text).small().show(ui, t).clicked()
                    {
                        out = Some(a);
                    }
                });
            });
        });
    out
}

fn to_markdown(node: &Node) -> Option<Block> {
    Some(match node {
        Node::Heading { level, text } => Block::Heading {
            level: *level,
            text: parse_inline(text),
        },
        Node::Paragraph(p) => Block::Paragraph(parse_inline(p)),
        Node::List { items } => nest(&mut items.as_slice(), 0),
        Node::Quote(q) => Block::Quote(vec![Block::Paragraph(parse_inline(q))]),
        Node::Code { lang, code } => Block::Code {
            lang: lang.clone(),
            code: code.clone(),
        },
        Node::Rule => Block::Rule,
        Node::Table { header, rows } => {
            let cells = |row: &Vec<String>| row.iter().map(|c| parse_inline(c)).collect();
            Block::Table(markdown::Table {
                align: Vec::new(),
                header: cells(header),
                rows: rows.iter().map(cells).collect(),
            })
        }
        Node::Block(_) | Node::Image(_) | Node::Figure(_) => return None,
    })
}

/// The extracted list is flat, with a depth on each item.
fn nest(rest: &mut &[super::html_preview::Item], depth: usize) -> Block {
    let start = rest.first().and_then(|i| i.ordinal).map(u64::from);
    let mut items: Vec<Item> = Vec::new();
    while let Some((next, after)) = rest.split_first() {
        if next.depth < depth && !items.is_empty() {
            break;
        }
        if next.depth > depth {
            let inner = nest(rest, next.depth);
            match items.last_mut() {
                Some(item) => item.body.push(inner),
                None => items.push(Item {
                    task: None,
                    body: vec![inner],
                }),
            }
            continue;
        }
        *rest = after;
        items.push(Item {
            task: None,
            body: vec![Block::Text(parse_inline(&next.text))],
        });
    }
    Block::List { start, items }
}

/// The block host for blocks inside the reader.
fn host(s: &AppState, r: &Reader, o: &crate::backend::documents::Opened) -> BlockHost {
    // Choose needs a composer on screen: the docked pane's workspace chat.
    let chat_session_id = r
        .workspace_id
        .as_deref()
        .and_then(|w| s.active_session_id(w))
        .map(str::to_string);
    BlockHost {
        enabled: s
            .settings
            .get("rich_blocks_enabled")
            .is_none_or(|v| v != "false"),
        streaming: false,
        workspace_id: r.workspace_id.clone(),
        worktree: None,
        files: None,
        source: None,
        chat_session_id,
        document: Some((o.document.id.clone(), o.content.version.number)),
    }
}

/// A pair of independent read-only views. Prefer a vertical layout when
/// splitting the available space would leave no room for a chart.
pub(super) fn pair(
    ui: &mut egui::Ui,
    s: &AppState,
    t: &ThemeTokens,
    r: &Reader,
    older: &crate::backend::documents::Opened,
    newer: &crate::backend::documents::Opened,
) {
    let width = ui.available_width();
    let stacked = width < 576.;
    let h = if stacked {
        240.
    } else {
        (ui.clip_rect().height() - 115.).max(210.)
    };
    let w = if stacked { width } else { (width - 8.) / 2. };
    let style = markdown::Style::chat(t);
    let ctx = ui.ctx().clone();
    let (_, pair) = ui.allocate_space(vec2(width, if stacked { h * 2. + 8. } else { h }));
    let offset = if stacked {
        vec2(0., h + 8.)
    } else {
        vec2(w + 8., 0.)
    };
    for (label_, o, origin) in [("From", older, pair.min), ("To", newer, pair.min + offset)] {
        let v = &o.content.version;
        let rect = Rect::from_min_size(origin, vec2(w, h));
        let mut inner = ui.new_child(
            UiBuilder::new()
                .id_salt((&v.id, label_))
                .max_rect(rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        inner.set_clip_rect(rect.intersect(ui.clip_rect()));
        inner
            .painter()
            .rect_filled(rect, t.radii.sm as u8, t.c.surface_raised);
        inner.spacing_mut().item_spacing = vec2(0., 4.);
        Frame::NONE
            .inner_margin(Margin::symmetric(8, 4))
            .show(&mut inner, |ui| {
                label(
                    ui,
                    text(
                        format!("{label_} v{}", v.number),
                        Type::Caption,
                        t.c.text_muted,
                    ),
                );
            });
        ScrollArea::vertical()
            .id_salt(("comparison", &v.id))
            .auto_shrink([false, false])
            .show(&mut inner, |ui| {
                Frame::NONE.inner_margin(8).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut host = host(s, r, o);
                    host.chat_session_id = None;
                    blocks::with_host(&ctx, host, || {
                        for (i, node) in o.preview.nodes.iter().enumerate() {
                            draw_node(
                                ui,
                                t,
                                node,
                                &o.preview,
                                o.resources.as_ref(),
                                &style,
                                (&v.id, i),
                            );
                            ui.add_space(4.);
                        }
                    });
                });
            });
    }
}

fn body_preview(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    target: &Target,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    p: &Preview,
) {
    if p.nodes.is_empty() {
        label(
            ui,
            text(
                "This document has no static content to preview. Open it in your browser.",
                Type::Body,
                t.c.text_muted,
            ),
        );
        return;
    }
    let style = markdown::Style::chat(t);
    let host = host(s, r, o);
    let mut clicked: Option<Option<usize>> = None;
    let ctx = ui.ctx().clone();
    blocks::with_host(&ctx, host, || {
        for (i, node) in p.nodes.iter().enumerate() {
            let selected = r.selected == Some(i);
            let bg = ui.painter().add(egui::Shape::Noop);
            let resp = ui
                .scope_builder(UiBuilder::new().sense(Sense::click()), |ui| {
                    ui.set_width(ui.available_width());
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 10,
                            right: 6,
                            top: 3,
                            bottom: 3,
                        })
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            draw_node(
                                ui,
                                t,
                                node,
                                p,
                                o.resources.as_ref(),
                                &style,
                                (&o.document.id, i),
                            );
                        });
                })
                .response;
            let rect = resp.rect;
            if selected || resp.hovered() {
                let fill = if selected {
                    t.c.accent_bg
                } else {
                    t.c.hover_bg_subtle
                };
                ui.painter()
                    .set(bg, egui::Shape::rect_filled(rect, radius(t.radii.sm), fill));
                if selected {
                    ui.painter().vline(
                        rect.left() + 1.0,
                        rect.y_range(),
                        Stroke::new(2.0, t.c.accent_primary),
                    );
                }
            }
            if resp.clicked() && p.quote(i).is_some() {
                clicked = Some(if selected { None } else { Some(i) });
            }
            ui.add_space(4.0);
        }
    });
    if let Some(section) = clicked {
        act(
            s,
            DocsAction::Select {
                target: target.clone(),
                section,
            },
        );
    }
}

pub(crate) fn draw_node(
    ui: &mut egui::Ui,
    t: &ThemeTokens,
    node: &Node,
    p: &Preview,
    resources: Option<&serde_json::Value>,
    style: &markdown::Style,
    salt: (&str, usize),
) {
    match node {
        Node::Block(bi) => {
            if let Some(b) = p.extraction.blocks.get(*bi) {
                blocks::document_block(ui, t, b, resources, (salt.0, "cd", *bi));
            }
        }
        Node::Image(art) => {
            if !art.show(ui) {
                figure_fallback(ui, t, &art.alt);
            }
        }
        Node::Figure(alt) => figure_fallback(ui, t, alt),
        other => {
            if let Some(b) = to_markdown(other) {
                markdown::render_blocks(ui, t, std::slice::from_ref(&b), style, salt);
            }
        }
    }
}

fn figure_fallback(ui: &mut egui::Ui, t: &ThemeTokens, alt: &str) {
    Frame::NONE
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                crate::ui::icons::icon(ui, "file-image", 14.0, t.c.text_dim);
                label(
                    ui,
                    text(
                        format!("{alt} — open in browser to view"),
                        Type::Caption,
                        t.c.text_muted,
                    ),
                );
            });
        });
}

fn footer(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    r: &Reader,
    o: &crate::backend::documents::Opened,
    preview: Option<&Preview>,
    (slot, selected): (egui::Id, Option<String>),
) {
    let rect = Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 44.0));
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(16.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 8.0;
    let has_chat = s
        .selected_workspace
        .as_deref()
        .and_then(|w| s.active_session_id(w))
        .is_some();
    let doc = &o.document;
    let version = o.content.version.number;
    let quote = r.selected.and_then(|i| preview.and_then(|p| p.quote(i)));
    let ask = |quote: Option<String>| DocsAction::AskAbout {
        doc_id: doc.id.clone(),
        title: doc.title.clone(),
        version,
        quote,
    };
    if let Some(q) = &selected {
        if Button::primary(crate::i18n::t("documents", "ask.ask_about_this"))
            .icon("reply-into")
            .small()
            .enabled(has_chat)
            .show(&mut row, t)
            .on_disabled_hover_text("Open a workspace chat to ask about a document")
            .clicked()
        {
            act(s, ask(Some(q.clone())));
            super::selection::clear(row.ctx(), slot);
        }
        if Button::new(crate::i18n::t("documents", "ask.copy"))
            .icon("copy")
            .small()
            .show(&mut row, t)
            .clicked()
        {
            s.act(Action::Copy(q.clone()));
            s.toasts.push(
                crate::backend::ToastKind::Info,
                crate::i18n::t("documents", "ask.copied"),
            );
        }
    } else if let Some(q) = &quote {
        if Button::primary(crate::i18n::t("documents", "ask.ask_about_this"))
            .icon("reply-into")
            .small()
            .enabled(has_chat)
            .show(&mut row, t)
            .on_disabled_hover_text("Open a workspace chat to ask about a document")
            .clicked()
        {
            act(s, ask(Some(q.clone())));
            act(
                s,
                DocsAction::Select {
                    target: if r.workspace_id.is_some() {
                        Target::Pane
                    } else {
                        Target::Library
                    },
                    section: None,
                },
            );
        }
        let n = q.chars().count();
        label(
            &mut row,
            text_font(
                format!("{n} characters selected"),
                mono(Type::Meta.size(), Weight::Regular),
                t.c.text_dim,
            ),
        );
    } else {
        if Button::new("Ask about this document")
            .icon("chat")
            .small()
            .enabled(has_chat)
            .show(&mut row, t)
            .on_disabled_hover_text("Open a workspace chat to ask about a document")
            .clicked()
        {
            act(s, ask(None));
        }
        if preview.is_some() {
            label(
                &mut row,
                text("Click a section to quote it", Type::Caption, t.c.text_faint),
            );
        }
    }
    ui.advance_cursor_after_rect(rect);
    let _ = Color32::TRANSPARENT;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_current_version_says_so() {
        assert_eq!(version_item(3, 3), "v3 (latest)");
        assert_eq!(version_item(2, 3), "v2");
    }

    #[test]
    fn header_reserves_non_overlapping_space_for_each_control() {
        for width in 160..900 {
            for pane in [false, true] {
                for status in [73., 101., 128.] {
                    let l = header_layout(width as f32, (39., status), pane);
                    let controls =
                        24. + if pane { 28. } else { 0. } + if l.compact { 0. } else { 112. };
                    let content = l.title
                        + 39.
                        + 16.
                        + if l.show_icon { 24. } else { 0. }
                        + if l.status_below { 0. } else { status + 8. };
                    assert!(controls + content <= width as f32, "{l:?} in {width}");
                }
            }
        }
        let compact = header_layout(305., (24., 94.), false);
        assert!(compact.compact && !compact.status_below);
        assert!(!header_layout(820., (24., 94.), true).compact);
    }
}
