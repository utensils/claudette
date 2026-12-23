//! A Level-3 confirmation dialog
//! for destructive actions: discard changes, delete an untracked file,
//! close a dirty tab, restore a checkpoint. Confirming queues `action`.

use egui::{Align, Frame, Id, Key, Layout, Margin, Modal, Ui};

use crate::explorer::Intent;
use crate::repo_ops::RepoAction;
use crate::state::Action;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::primitives::{paint_focus_ring, radius};

/// Outer dimensions of the shared dialog, including the frame.
pub fn bounds(ctx: &egui::Context, max_width: f32) -> (f32, f32) {
    let screen = ctx.content_rect();
    let width = max_width.min(screen.width() * 0.92);
    // UI zoom scales the 80vh cap too. Keep space for the macOS
    // window controls even when the viewport narrows at large text sizes.
    let zoom = ctx.zoom_factor();
    let inset = if cfg!(target_os = "macos") && (screen.width() - width) * zoom < 180. {
        40. / zoom
    } else {
        16.
    };
    let height = (screen.height() * 0.80 * zoom.max(1.)).min(screen.height() - 2. * inset);
    (width, height)
}

#[derive(Debug, Clone)]
pub struct Confirm {
    pub title: String,
    pub body: String,
    pub confirm: String,
    pub danger: bool,
    pub action: Action,
}

/// A dialog's action row: right-aligned, but added (and so tabbed) left to
/// right. Its width comes from the last
/// pass; a row too wide for the dialog stacks instead.
pub fn actions<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    // Unbounded while measuring, so no button truncates itself to fit.
    const UNBOUNDED: f32 = 10_000.0;
    let id = ui.next_auto_id().with("dialog-actions");
    let width = ui.available_width();
    let known = ui.data(|d| d.get_temp::<f32>(id));
    let stacked = known.is_some_and(|w| w > width + 0.5);
    let start = ui.cursor().min;
    let (offset, size, layout) = if stacked {
        let layout = Layout::top_down(Align::Max);
        (0.0, egui::vec2(width, UNBOUNDED), layout)
    } else {
        let (offset, room) = known.map_or((0.0, UNBOUNDED), |w| (width - w, w + 1.0));
        let layout = Layout::left_to_right(Align::Min);
        (offset.max(0.0), egui::vec2(room, 30.0), layout)
    };
    let rect = egui::Rect::from_min_size(start + egui::vec2(offset, 0.0), size);
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(layout));
    let out = add(&mut row);
    let used = row.min_rect();
    if !stacked && known.is_none_or(|w| (w - used.width()).abs() > 0.5) {
        ui.data_mut(|d| d.insert_temp(id, used.width()));
        ui.ctx().request_discard("dialog action row width");
    }
    ui.allocate_rect(
        egui::Rect::from_min_size(start, egui::vec2(width, used.height())),
        egui::Sense::hover(),
    );
    out
}

/// A dialog. It appears at once: only menus fade in.
pub fn new(id: Id) -> Modal {
    Modal::new(id).area(area(id))
}

/// The area of a dialog that needs its own size or place.
pub fn area(id: Id) -> egui::Area {
    Modal::default_area(id).fade_in(false)
}

/// Draw the dialog. Returns `Some(true)` on confirm, `Some(false)` on
/// cancel (button, Esc, or a backdrop click), `None` while open.
pub fn show(ctx: &egui::Context, t: &ThemeTokens, c: &Confirm) -> Option<bool> {
    let screen = ctx.content_rect();
    // 420px including border, the title and action row
    // stay reachable even with a deep path at the largest UI zoom.
    let width = (screen.width() - 32.0).clamp(190.0, 420.0) - 42.0;
    let max_body = (screen.height() * 0.8 - 124.0).max(40.0);
    let id = Id::unique("claudette-confirm");
    let modal = crate::ui::modal::new(id)
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(frame(t))
        .show(ctx, |ui: &mut Ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing.y = 16.0;
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&c.title)
                        .font(sans(16.0, Weight::SemiBold))
                        .line_height(Some(22.4))
                        .color(t.c.text_primary),
                )
                .truncate(),
            );
            egui::ScrollArea::vertical()
                .id_salt(("warning", &c.title, &c.body))
                .max_height(max_body)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 12.0;
                    for body in warning_boxes(c) {
                        Frame::NONE
                            .fill(t.c.chat_system_bg)
                            .corner_radius(6.0)
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.add(egui::Label::new(warning(c, body, t)).wrap());
                            });
                    }
                });
            let cancel = crate::i18n::t("common", "cancel");
            let font = sans(Type::Body.size(), Weight::Regular);
            let measure = |text: &str| {
                ui.painter()
                    .layout_no_wrap(text.into(), font.clone(), t.c.text_primary)
                    .size()
                    .x
                    + 34.0
            };
            let (yes, no) = (measure(&c.confirm), measure(cancel));
            actions(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::splat(8.0);
                let cancel = action_button(ui, t, cancel, no.min(width), false);
                let ok = action_button(ui, t, &c.confirm, yes.min(width), c.danger);
                if cancel.clicked() {
                    Some(false)
                } else if ok.clicked() {
                    Some(true)
                } else {
                    None
                }
            })
        });
    if modal.should_close() {
        return Some(false);
    }
    // Never let the key which opened a dialog (or auto-repeat) accept it.
    if ctx.input(|i| i.key_pressed(Key::Enter)) {
        let fresh = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Key {
                        key: Key::Enter,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if modifiers.is_none()
                )
            })
        });
        // A destructive dialog needs its button focused (the dialog
        // has no Enter handler of its own).
        return (modal.is_top_modal && !modal.any_popup_open && fresh)
            .then(|| modal.inner.or(enter_accepts(c).then_some(true)))
            .flatten();
    }
    modal.inner
}

/// Enter alone accepts only what is harmless to accept by accident. An address
/// a document chose is not: that dialog starts on Cancel.
fn enter_accepts(c: &Confirm) -> bool {
    !c.danger && !matches!(c.action, Action::OpenUrl(_))
}

/// The `<strong>` part of a warning, found through the locale template
/// (the body itself carries no markup).
fn strong_name(body: &str) -> Option<(&str, &str, &str)> {
    let keys = [
        "delete_workspace_warning",
        "remove_repo_warning",
        "nightly_warning",
    ];
    keys.iter().find_map(|key| {
        let template = crate::i18n::t("modals", key);
        let (before, rest) = template.split_once("<strong>")?;
        let (_, after) = rest.split_once("</strong>")?;
        let tail = body.strip_prefix(before)?;
        let end = tail.find(after)?;
        Some((&body[..before.len()], &tail[..end], &tail[end..]))
    })
}

/// The host of the address in `body`, which a link's text may not have shown.
/// Any `userinfo@` prefix before the host is never bolded.
fn strong_host<'a>(body: &'a str, url: &str) -> Option<(&'a str, &'a str, &'a str)> {
    let after_scheme = url.split_once("://")?.1;
    let authority = after_scheme.split(['/', '?', '#']).next()?;
    let (prefix_len, host) = match authority.rsplit_once('@') {
        Some((user, host)) => (user.len() + 1, host),
        None => (0, authority),
    };
    if host.is_empty() {
        return None;
    }
    let start = body.rfind(url)? + url.len() - after_scheme.len() + prefix_len;
    let end = start + host.len();
    Some((&body[..start], &body[start..end], &body[end..]))
}

/// Removing a repository puts what would be destroyed in a box of its own.
fn warning_boxes(c: &Confirm) -> Vec<&str> {
    match c.action {
        Action::Repo(RepoAction::Remove(_)) => c.body.split("\n\n").collect(),
        _ => vec![&c.body],
    }
}

fn warning(c: &Confirm, body: &str, t: &ThemeTokens) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let mut add = |v: &str, weight| {
        job.append(
            v,
            0.0,
            egui::TextFormat {
                font_id: sans(Type::Caption.size(), weight),
                color: t.c.text_muted,
                line_height: Some(18.6),
                ..Default::default()
            },
        )
    };
    if let Action::Explorer(Intent::ConfirmTrash { path, .. }) = &c.action
        && let Some((before, after)) = body.split_once(path)
    {
        add(before, Weight::Regular);
        add(path, Weight::SemiBold);
        add(after, Weight::Regular);
    } else if let Action::OpenUrl(url) = &c.action
        && let Some((before, host, after)) = strong_host(body, url)
    {
        add(before, Weight::Regular);
        add(host, Weight::SemiBold);
        add(after, Weight::Regular);
    } else if let Some((before, name, after)) = strong_name(body) {
        add(before, Weight::Regular);
        add(name, Weight::SemiBold);
        add(after, Weight::Regular);
    } else {
        add(body, Weight::Regular);
    }
    job
}

/// The shared card and action treatment.
pub fn frame(t: &ThemeTokens) -> Frame {
    Frame::NONE
        .fill(t.c.app_bg)
        .stroke(egui::Stroke::new(1.0, t.c.sidebar_border))
        .corner_radius(radius(t.radii.xl))
        .shadow(t.shadow_lg.to_egui())
        .inner_margin(Margin {
            left: 20,
            right: 20,
            top: 16,
            bottom: 20,
        })
}

pub fn button(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    danger: bool,
    enabled: bool,
) -> egui::Response {
    styled_button(ui, t, label, danger, enabled, t.c.selected_bg)
}

/// The primary dialog button.
pub(crate) fn primary_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    enabled: bool,
) -> egui::Response {
    styled_button(ui, t, label, false, enabled, t.c.accent_bg)
}

fn styled_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    danger: bool,
    enabled: bool,
    fill: egui::Color32,
) -> egui::Response {
    let natural = ui
        .painter()
        .layout_no_wrap(
            label.to_owned(),
            sans(13., Weight::Regular),
            t.c.text_primary,
        )
        .size()
        .x
        + 34.;
    let width = natural.min(ui.available_width().max(28.));
    ui.add_enabled_ui(enabled, |ui| {
        painted_button(ui, t, label, width, danger, fill)
    })
    .inner
}

pub(crate) fn action_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    width: f32,
    danger: bool,
) -> egui::Response {
    painted_button(ui, t, label, width, danger, t.c.selected_bg)
}

fn painted_button(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    width: f32,
    danger: bool,
    fill: egui::Color32,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(width, 30.0), egui::Sense::click());
    let (border, fg, hover) = if danger {
        (t.c.accent_error, t.c.accent_error, t.c.accent_error_hover)
    } else {
        (t.c.divider, t.c.text_primary, t.c.hover_bg)
    };
    let bg = if resp.hovered() { hover } else { fill };
    let g = crate::ui::primitives::truncated(
        ui,
        label,
        sans(Type::Body.size(), Weight::Regular),
        fg,
        (width - 12.0).max(1.0),
    );
    let p = ui.painter();
    p.rect(
        r,
        6.0,
        bg,
        egui::Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    if resp.has_focus() {
        paint_focus_ring(p, r, 6.0, t);
    }
    let cut = g.elided;
    p.galley(r.center() - g.size() / 2.0, g, fg);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if cut { resp.on_hover_text(label) } else { resp }
}

/// Overlay pass: show `s.confirm`, queue its action on confirm.
pub fn run(ctx: &egui::Context, t: &ThemeTokens, s: &mut crate::state::AppState) {
    let Some(c) = s.confirm.clone() else { return };
    match show(ctx, t, &c) {
        Some(true) => {
            s.confirm = None;
            s.act(c.action);
        }
        Some(false) => {
            if let Action::Explorer(Intent::ConfirmTrash { ws, .. }) = c.action {
                s.explorer.focus = Some(ws);
            }
            s.confirm = None;
        }
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_delete_warning_finds_the_name_to_embolden() {
        let body = crate::guards::delete_body("ws-1", crate::guards::LossState::Checking, 0);
        let (before, name, after) = strong_name(&body).unwrap();
        assert_eq!(name, "ws-1");
        assert_eq!(format!("{before}{name}{after}"), body);
        assert!(strong_name("Move example.md to Trash?").is_none());
    }

    #[test]
    fn an_address_to_open_shows_its_host_and_needs_more_than_enter() {
        let url = "https://evil.example:8443/bank.example?q#f";
        let body = format!("Check it.\n\n{url}");
        let (before, host, after) = strong_host(&body, url).unwrap();
        assert_eq!(host, "evil.example:8443");
        assert_eq!(format!("{before}{host}{after}"), body);
        let mut c = fixture();
        c.danger = false;
        assert!(enter_accepts(&c));
        c.action = Action::OpenUrl(url.into());
        assert!(!enter_accepts(&c));
    }

    fn fixture() -> Confirm {
        Confirm {
            title: "Delete file?".into(),
            body: "Move example.md to Trash?".into(),
            confirm: "Delete".into(),
            danger: true,
            action: Action::Explorer(Intent::ConfirmTrash {
                ws: "w".into(),
                path: "example.md".into(),
                undo: false,
            }),
        }
    }

    fn frame(
        ctx: &egui::Context,
        t: &ThemeTokens,
        c: &Confirm,
        key: Option<Key>,
        hold: bool,
    ) -> Option<bool> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(440.0, 290.0),
            )),
            ..Default::default()
        };
        if let Some(key) = key {
            for pressed in [true, false] {
                input.events.push(egui::Event::Key {
                    key,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                    physical_key: Some(key),
                });
                if hold {
                    break;
                }
            }
        }
        let mut choice = None;
        let mut output = ctx.run_ui(input, |ui| choice = show(ui.ctx(), t, c));
        output.textures_delta.clear();
        choice
    }

    #[test]
    fn a_fresh_enter_accepts_a_visible_dialog_and_repeat_does_not() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut c = fixture();
        c.danger = false;
        // egui determines repeat from the preceding frame's down keys.
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Enter), true), None);
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Enter), false), None);
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Enter), false), Some(true));
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Escape), false), Some(false));
    }

    #[test]
    fn enter_never_confirms_a_destructive_dialog_on_its_own() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let c = fixture();
        for key in [None, None, Some(Key::Enter), None, Some(Key::Enter)] {
            assert_eq!(frame(&ctx, &t, &c, key, false), None);
        }
        // Focused with Tab (Cancel comes first), it is an ordinary button.
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Tab), false), None);
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Tab), false), None);
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Enter), false), Some(true));
    }

    #[test]
    fn strong_host_never_bolds_userinfo_prefix() {
        let url = "https://bank.example@evil.example/login";
        let body = format!("Open this link?\n\n{url}");
        let (before, host, after) = strong_host(&body, url).expect("host");
        assert_eq!(host, "evil.example");
        assert_eq!(before, "Open this link?\n\nhttps://bank.example@");
        assert_eq!(after, "/login");

        let plain = "https://docs.example.org/guide?a=1";
        let body2 = format!("Open?\n\n{plain}");
        let (_, host2, after2) = strong_host(&body2, plain).expect("host");
        assert_eq!(host2, "docs.example.org");
        assert_eq!(after2, "/guide?a=1");
    }

    #[test]
    fn enter_on_the_cancel_button_does_not_trigger_a_destructive_action() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut c = fixture();
        c.body = format!("Move {}example.md to Trash?", "nested/".repeat(70));
        for key in [None, None, Some(Key::Tab)] {
            assert_eq!(frame(&ctx, &t, &c, key, false), None);
        }
        assert_eq!(frame(&ctx, &t, &c, Some(Key::Enter), false), Some(false));
    }

    /// Action rows tab in the order they read: Cancel, then
    /// the action, pinned to the right edge.
    #[test]
    fn an_action_row_reads_and_tabs_left_to_right_from_the_right_edge() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let frame = |key: Option<Key>| {
            let events = key.map(|key| egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
            let input = egui::RawInput {
                events: events.into_iter().collect(),
                ..Default::default()
            };
            let mut row = None;
            let mut out = ctx.run_ui(input, |ui| {
                ui.set_width(300.0);
                let right = ui.max_rect().left() + 300.0;
                row = Some(actions(ui, |ui| {
                    let cancel = action_button(ui, &t, "Cancel", 80.0, false);
                    let ok = action_button(ui, &t, "Delete", 80.0, true);
                    (cancel, ok, right)
                }));
            });
            out.textures_delta.clear();
            row.unwrap()
        };
        frame(None);
        let (cancel, ok, right) = frame(None);
        assert!(cancel.rect.right() < ok.rect.left());
        assert!((ok.rect.right() - right).abs() < 1.0, "{ok:?} {right}");
        frame(Some(Key::Tab));
        assert!(frame(None).0.has_focus(), "Cancel first");
        frame(Some(Key::Tab));
        assert!(frame(None).1.has_focus(), "then the action");
    }
}
