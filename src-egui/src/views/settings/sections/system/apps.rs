//! System › Apps: the
//! default terminal picker and the curated "Open in app" menu
//! (`workspace_apps_menu = {"shown": [...]}`; absent = show everything).
//! Detection runs once each time the section opens.

use egui::{Color32, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use super::{kit, send};
use crate::backend::settings::system::Cmd;
use crate::backend::settings::system::app_icons;
use crate::backend::settings::system::apps::{AppCategory, DetectedApp};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};
use crate::views::Cx;
use crate::views::settings::widgets::{self, Row, galley, row};

const MENU_KEY: &str = "workspace_apps_menu";
const TERMINAL_KEY: &str = "default_terminal_app_id";

#[derive(Debug, Default)]
pub struct State {
    /// `detectedApps`; `None` until the first probe returns.
    pub detected: Option<Vec<DetectedApp>>,
}

fn s_t(key: &'static str) -> &'static str {
    t("settings", key)
}

/// The stored allowlist (`null` = not customised); malformed values fall
/// back to "show everything", as at startup.
pub fn shown_ids(raw: Option<&str>) -> Option<Vec<String>> {
    let v: serde_json::Value = serde_json::from_str(raw?).ok()?;
    let arr = v.get("shown")?.as_array()?;
    Some(
        arr.iter()
            .filter_map(|x| x.as_str().map(str::to_string))
            .collect(),
    )
}

/// `splitMenuApps`: category order; with an
/// allowlist, its order (stale ids and duplicates dropped) and the rest
/// under "More".
pub fn split_menu_apps<'a>(
    detected: &'a [DetectedApp],
    shown_ids: Option<&[String]>,
) -> (Vec<&'a DetectedApp>, Vec<&'a DetectedApp>) {
    let mut ordered: Vec<&DetectedApp> = detected.iter().collect();
    ordered.sort_by_key(|a| a.category.order());
    let Some(ids) = shown_ids else {
        return (ordered, Vec::new());
    };
    let mut shown: Vec<&DetectedApp> = Vec::new();
    for id in ids {
        if let Some(app) = detected.iter().find(|a| &a.id == id)
            && !shown.iter().any(|s| s.id == app.id)
        {
            shown.push(app);
        }
    }
    let more = ordered
        .into_iter()
        .filter(|a| !shown.iter().any(|s| s.id == a.id))
        .collect();
    (shown, more)
}

/// The header and New Chat use the exact order shown by Settings.
pub(crate) fn menu(s: &AppState) -> (Vec<&DetectedApp>, Vec<&DetectedApp>) {
    let detected = s
        .settings_ui
        .system
        .apps
        .detected
        .as_deref()
        .unwrap_or_default();
    let ids = shown_ids(s.settings.get(MENU_KEY).map(String::as_str));
    split_menu_apps(detected, ids.as_deref())
}

/// Defer detection to the first workspace header. An empty list also
/// marks a pending probe, so repainting cannot enqueue another one.
pub(crate) fn ensure_detected(s: &mut AppState) {
    if s.settings_ui.system.apps.detected.is_none() {
        s.settings_ui.system.apps.detected = Some(Vec::new());
        send(s, Cmd::DetectApps);
    }
}

fn persist(s: &mut AppState, next: Option<Vec<String>>) {
    match next {
        None => s.delete_setting(MENU_KEY),
        Some(ids) => s.set_setting(MENU_KEY, serde_json::json!({ "shown": ids }).to_string()),
    }
}

/// `AppIcon` fallback: a 22px tile with the category glyph (editors on
/// `--selected-bg` in `--tool-read`, terminals in `--tool-bash`).
fn app_icon(ui: &Ui, t: &ThemeTokens, center: egui::Pos2, app: Option<&DetectedApp>) {
    let r = Rect::from_center_size(center, Vec2::splat(22.0));
    let p = ui.painter();
    if app.is_some_and(|a| app_icons::paint(p, r, &a.id)) {
        return;
    }
    let category = app.map(|a| a.category);
    let (bg, fg, glyph) = match category {
        Some(c @ (AppCategory::Editor | AppCategory::Ide)) => {
            (t.c.selected_bg, t.c.tool_read, c.glyph())
        }
        Some(c) => (t.c.hover_bg, t.c.text_primary, c.glyph()),
        None => (t.c.terminal_bg, t.c.tool_bash, "terminal"),
    };
    p.rect_filled(r, radius(t.radii.md), bg);
    icons::paint(
        p,
        Rect::from_center_size(center, Vec2::splat(14.0)),
        glyph,
        fg,
    );
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, opened: bool) {
    let t_ = cx.t;
    if opened {
        send(s, Cmd::DetectApps);
    }
    widgets::section_title(ui, t_, s_t("apps_title"));
    let probed = s.settings_ui.system.apps.detected.is_some();
    let detected = s
        .settings_ui
        .system
        .apps
        .detected
        .clone()
        .unwrap_or_default();
    default_terminal(ui, s, cx, &detected);

    let ids = shown_ids(s.settings.get(MENU_KEY).map(String::as_str));
    let customized = ids.is_some();
    let (shown, more) = split_menu_apps(&detected, ids.as_deref());
    let mut next: Option<Option<Vec<String>>> = None;
    let current: Vec<String> = shown.iter().map(|a| a.id.clone()).collect();
    kit::field_group(ui, t_, |ui| {
        kit::field_label(ui, t_, s_t("apps_menu_label"));
        kit::text_block(
            ui,
            s_t("apps_menu_desc"),
            12.0,
            Weight::Regular,
            t_.c.text_dim,
            18.6,
        );
        ui.add_space(12.0);
        if !probed {
            // Detection in flight: nothing to say yet.
        } else if detected.is_empty() {
            kit::text_block(
                ui,
                s_t("apps_menu_empty"),
                13.0,
                Weight::Regular,
                t_.c.text_dim,
                20.0,
            );
        } else {
            let w = ui.available_width();
            let col_w = ((w - 16.0) / 2.0).floor();
            let top = ui.cursor().min;
            let left_rect = Rect::from_min_size(top, vec2(col_w, 0.0));
            let right_rect =
                Rect::from_min_size(pos2(top.x + col_w + 16.0, top.y), vec2(col_w, 0.0));
            let stretch = list_height(shown.len()).max(list_height(more.len()));
            let h1 = list(
                ui,
                t_,
                left_rect,
                s_t("apps_menu_shown_heading"),
                s_t("apps_menu_shown_empty"),
                &shown,
                stretch,
                |ui, i, app| {
                    let n = shown.len();
                    let mut out = None;
                    let mv = |d: isize| {
                        let mut ids = current.clone();
                        let j = (i as isize + d) as usize;
                        ids.swap(i, j);
                        Some(ids)
                    };
                    if action_btn(
                        ui,
                        t_,
                        "chevron-up",
                        &tf("settings", "apps_menu_move_up", &[("app", &app.name)]),
                        i > 0,
                    ) {
                        out = mv(-1);
                    }
                    if action_btn(
                        ui,
                        t_,
                        "chevron-down",
                        &tf("settings", "apps_menu_move_down", &[("app", &app.name)]),
                        i + 1 < n,
                    ) {
                        out = mv(1);
                    }
                    if action_btn(
                        ui,
                        t_,
                        "remove",
                        &tf("settings", "apps_menu_remove", &[("app", &app.name)]),
                        true,
                    ) {
                        out = Some(current.iter().filter(|x| **x != app.id).cloned().collect());
                    }
                    out
                },
            );
            let h2 = list(
                ui,
                t_,
                right_rect,
                s_t("apps_menu_more_heading"),
                s_t("apps_menu_more_empty"),
                &more,
                stretch,
                |ui, _, app| {
                    action_btn(
                        ui,
                        t_,
                        "add",
                        &tf("settings", "apps_menu_add", &[("app", &app.name)]),
                        true,
                    )
                    .then(|| {
                        let mut ids = current.clone();
                        ids.push(app.id.clone());
                        ids
                    })
                },
            );
            if let Some(ids) = h1.1.or(h2.1) {
                next = Some(Some(ids));
            }
            ui.allocate_exact_size(vec2(w, h1.0.max(h2.0)), Sense::hover());
        }
        if !detected.is_empty() || customized {
            ui.add_space(12.0);
            let label = s_t("apps_menu_reset");
            let g = galley(ui, label, sans(13.0, Weight::Regular), t_.c.text_muted);
            let bw = g.size().x + 26.0;
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                let sense = if customized {
                    Sense::click()
                } else {
                    Sense::hover()
                };
                let (r, resp) = ui.allocate_exact_size(vec2(bw, 28.0), sense);
                let alpha = if customized { 1.0 } else { 0.5 };
                let hovered = customized && resp.hovered();
                ui.painter().rect(
                    r,
                    radius(t_.radii.md),
                    if hovered {
                        t_.c.hover_bg
                    } else {
                        Color32::TRANSPARENT
                    },
                    Stroke::new(1.0, t_.c.divider.gamma_multiply(alpha)),
                    StrokeKind::Inside,
                );
                let fg = if hovered {
                    t_.c.text_primary
                } else {
                    t_.c.text_muted
                }
                .gamma_multiply(alpha);
                ui.painter().galley(
                    pos2(r.left() + 13.0, r.center().y - g.size().y / 2.0),
                    g,
                    fg,
                );
                if resp.clicked() {
                    next = Some(None);
                }
            });
        }
    });
    if let Some(n) = next {
        persist(s, n);
    }
}

/// One `.iconButton` (26px, muted, hover wash); `true` when clicked.
fn action_btn(ui: &mut Ui, t: &ThemeTokens, glyph: &str, tip: &str, enabled: bool) -> bool {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(26.0), sense);
    let hovered = enabled && resp.hovered();
    if hovered {
        ui.painter()
            .rect_filled(r, radius(t.radii.md), t.c.hover_bg);
    }
    let fg = if hovered {
        t.c.text_primary
    } else {
        t.c.text_muted
    }
    .gamma_multiply(if enabled { 1.0 } else { 0.4 });
    icons::paint(
        ui.painter(),
        Rect::from_center_size(r.center(), Vec2::splat(14.0)),
        glyph,
        fg,
    );
    resp.on_hover_text(tip).clicked()
}

/// Natural height of a `.list` card holding `apps` rows.
fn list_height(apps: usize) -> f32 {
    let body = if apps == 0 {
        12.0 + 20.0 + 12.0
    } else {
        (apps as f32 * 35.0 - 1.0).min(320.0)
    };
    35.0 + body + 2.0
}

/// A `.list` card at `rect.min` (width `rect.width()`): header, rows with
/// `actions`; returns its height and any action result.
#[allow(clippy::too_many_arguments)]
fn list<R>(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    heading: &str,
    empty: &str,
    apps: &[&DetectedApp],
    min_h: f32,
    mut actions: impl FnMut(&mut Ui, usize, &DetectedApp) -> Option<R>,
) -> (f32, Option<R>) {
    let w = rect.width();
    let header_h = 8.0 + 18.0 + 8.0 + 1.0;
    let row_h = 4.0 + 26.0 + 4.0;
    let body_h = if apps.is_empty() {
        12.0 + 20.0 + 12.0
    } else {
        (apps.len() as f32 * (row_h + 1.0) - 1.0).min(320.0)
    };
    let h = (header_h + body_h + 2.0).max(min_h);
    let card = Rect::from_min_size(rect.min, vec2(w, h));
    let p = ui.painter().clone();
    p.rect(
        card,
        radius(t.radii.lg),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    let head = Rect::from_min_size(card.min + vec2(1.0, 1.0), vec2(w - 2.0, header_h - 1.0));
    let r = t.radii.lg.round() as u8;
    p.rect_filled(
        head,
        egui::CornerRadius {
            nw: r,
            ne: r,
            sw: 0,
            se: 0,
        },
        t.c.hover_bg_subtle,
    );
    p.hline(
        card.x_range(),
        head.bottom() + 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    let mut job = egui::text::LayoutJob::single_section(
        heading.to_uppercase(),
        egui::text::TextFormat {
            font_id: sans(12.0, Weight::SemiBold),
            color: t.c.text_dim,
            extra_letter_spacing: 0.36,
            ..Default::default()
        },
    );
    job.wrap.max_width = w - 24.0;
    let g = ui.fonts_mut(|f| f.layout_job(job));
    p.galley(
        pos2(
            card.left() + 12.0,
            head.top() + 8.0 + (18.0 - g.size().y) / 2.0,
        ),
        g,
        t.c.text_dim,
    );
    let body = Rect::from_min_size(
        pos2(card.left() + 1.0, head.bottom() + 1.0),
        vec2(w - 2.0, body_h),
    );
    let mut out = None;
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(body)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(body);
    if apps.is_empty() {
        child.add_space(12.0);
        child.horizontal(|ui| {
            ui.add_space(12.0);
            kit::text_block(ui, empty, 13.0, Weight::Regular, t.c.text_dim, 20.0);
        });
    } else {
        egui::ScrollArea::vertical()
            .id_salt(("apps-list", heading))
            .max_height(body_h)
            .auto_shrink([false, true])
            .show(&mut child, |ui| {
                ui.spacing_mut().item_spacing = Vec2::ZERO;
                for (i, app) in apps.iter().enumerate() {
                    let (rr, _) = ui.allocate_exact_size(vec2(w - 2.0, row_h), Sense::hover());
                    if i + 1 < apps.len() {
                        ui.painter().hline(
                            rr.x_range(),
                            rr.bottom() + 0.5,
                            Stroke::new(1.0, t.c.divider),
                        );
                        ui.add_space(1.0);
                    }
                    app_icon(
                        ui,
                        t,
                        pos2(rr.left() + 12.0 + 11.0, rr.center().y),
                        Some(app),
                    );
                    let actions_w = 3.0 * 26.0 + 4.0;
                    let name_w = rr.width() - 12.0 - 22.0 - 8.0 - 8.0 - actions_w - 8.0;
                    let ng = truncated(
                        ui,
                        &app.name,
                        sans(13.0, Weight::Regular),
                        t.c.text_primary,
                        name_w,
                    );
                    ui.painter().galley(
                        pos2(rr.left() + 42.0, rr.center().y - ng.size().y / 2.0),
                        ng,
                        t.c.text_primary,
                    );
                    let act = Rect::from_min_max(
                        pos2(rr.right() - 8.0 - actions_w, rr.top() + 4.0),
                        pos2(rr.right() - 8.0, rr.bottom() - 4.0),
                    );
                    let mut a = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(act)
                            .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    );
                    a.spacing_mut().item_spacing.x = 2.0;
                    // Right-to-left: draw the actions in a nested LTR strip.
                    a.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        if let Some(r) = actions(ui, i, app) {
                            out = Some(r);
                        }
                    });
                }
            });
    }
    (h, out)
}

fn default_terminal(ui: &mut Ui, s: &mut AppState, cx: &Cx, detected: &[DetectedApp]) {
    let t_ = cx.t;
    let terminals: Vec<&DetectedApp> = detected
        .iter()
        .filter(|a| a.category == AppCategory::Terminal)
        .collect();
    let stored = s
        .settings
        .get(TERMINAL_KEY)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let selected = stored
        .as_deref()
        .and_then(|id| terminals.iter().find(|a| a.id == id).copied());
    let label = selected
        .map(|a| a.name.as_str())
        .unwrap_or(s_t("workspace_apps_terminal_auto"));
    let width = 240.0;
    let mut pick: Option<Option<String>> = None;
    let popup_id = Id::unique("settings-default-terminal");
    row(
        ui,
        t_,
        Row::new("default-terminal", s_t("workspace_apps_default_terminal"))
            .desc(s_t("workspace_apps_default_terminal_desc"))
            .setting_row()
            .control(width, kit::ICON_BTN_H),
        |ui| {
            let (rect, resp) = ui.allocate_exact_size(vec2(width, kit::ICON_BTN_H), Sense::click());
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            let open = egui::Popup::is_id_open(ui.ctx(), popup_id);
            ui.painter().rect(
                rect,
                radius(t_.radii.md),
                t_.c.chat_input_bg,
                Stroke::new(1.0, if open { t_.c.text_dim } else { t_.c.divider }),
                StrokeKind::Inside,
            );
            app_icon(
                ui,
                t_,
                pos2(rect.left() + 13.0 + 11.0, rect.center().y),
                selected,
            );
            let g = truncated(
                ui,
                label,
                sans(13.0, Weight::Regular),
                t_.c.text_primary,
                width - 13.0 - 22.0 - 8.0 - 8.0 - 14.0 - 13.0,
            );
            ui.painter().galley(
                pos2(rect.left() + 43.0, rect.center().y - g.size().y / 2.0),
                g,
                t_.c.text_primary,
            );
            icons::paint(
                ui.painter(),
                Rect::from_center_size(
                    pos2(rect.right() - 13.0 - 7.0, rect.center().y),
                    Vec2::splat(14.0),
                ),
                "chevron-down",
                t_.c.text_primary,
            );
            egui::Popup::menu(&resp)
                .id(popup_id)
                .width(width.max(260.0))
                .frame(
                    egui::Frame::NONE
                        .fill(t_.c.sidebar_bg)
                        .stroke(Stroke::new(1.0, t_.c.divider))
                        .corner_radius(radius(t_.radii.md))
                        .shadow(t_.shadow_md.to_egui())
                        .inner_margin(egui::Margin::same(4)),
                )
                .show(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    let auto_selected = selected.is_none();
                    if option(
                        ui,
                        t_,
                        None,
                        s_t("workspace_apps_terminal_auto"),
                        Some(s_t("workspace_apps_terminal_auto_desc")),
                        auto_selected,
                    ) {
                        pick = Some(None);
                    }
                    for app in &terminals {
                        let sel = selected.is_some_and(|x| x.id == app.id);
                        if option(ui, t_, Some(app), &app.name, None, sel) {
                            pick = Some(Some(app.id.clone()));
                        }
                    }
                    if terminals.is_empty() {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.add_space(8.0);
                            kit::text_block(
                                ui,
                                s_t("workspace_apps_no_terminals"),
                                12.0,
                                Weight::Regular,
                                t_.c.text_dim,
                                16.0,
                            );
                        });
                        ui.add_space(8.0);
                    }
                });
        },
    );
    if let Some(choice) = pick {
        if choice == stored {
            return;
        }
        match choice {
            None => s.delete_setting(TERMINAL_KEY),
            Some(id) => s.set_setting(TERMINAL_KEY, id),
        }
    }
}

/// `.appPickerOption`: icon, label (+ hint), check when selected.
fn option(
    ui: &mut Ui,
    t: &ThemeTokens,
    app: Option<&DetectedApp>,
    label: &str,
    hint: Option<&str>,
    selected: bool,
) -> bool {
    let w = ui.available_width();
    let h = if hint.is_some() { 44.0 } else { 38.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if resp.hovered() || selected {
        ui.painter().rect_filled(
            r,
            radius(t.radii.md),
            if resp.hovered() {
                t.c.hover_bg
            } else {
                t.c.selected_bg
            },
        );
    }
    app_icon(ui, t, pos2(r.left() + 8.0 + 11.0, r.center().y), app);
    let text_w = w - 8.0 - 22.0 - 8.0 - 22.0 - 8.0;
    let lg = truncated(
        ui,
        label,
        sans(13.0, Weight::Regular),
        t.c.text_primary,
        text_w,
    );
    match hint {
        Some(hint) => {
            let hg = truncated(ui, hint, sans(11.0, Weight::Regular), t.c.text_dim, text_w);
            let total = lg.size().y + 2.0 + hg.size().y;
            let y = r.center().y - total / 2.0;
            let lh = lg.size().y;
            ui.painter()
                .galley(pos2(r.left() + 38.0, y), lg, t.c.text_primary);
            ui.painter()
                .galley(pos2(r.left() + 38.0, y + lh + 2.0), hg, t.c.text_dim);
        }
        None => {
            ui.painter().galley(
                pos2(r.left() + 38.0, r.center().y - lg.size().y / 2.0),
                lg,
                t.c.text_primary,
            );
        }
    }
    if selected {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(r.right() - 8.0 - 7.0, r.center().y), Vec2::splat(14.0)),
            "check",
            t.c.text_primary,
        );
    }
    if resp.clicked() {
        ui.close();
        true
    } else {
        false
    }
}
