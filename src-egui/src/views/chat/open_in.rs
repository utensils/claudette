//! The header's "Open in …" split button:
//! a 30px bordered pill holding the primary app (38px) and a chevron menu
//! (28px) with the other targets.

use egui::{Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

use crate::backend::settings::system::app_icons;
use crate::backend::{
    Command,
    settings::system::apps::{AppCategory, DetectedApp},
};
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::icons;
use crate::ui::primitives::{radius, truncated};
use crate::views::settings::sections::system::apps;

pub(super) fn primary(s: &AppState) -> Option<&DetectedApp> {
    let (shown, more) = apps::menu(s);
    shown.first().or(more.first()).copied()
}

pub(super) fn open(s: &mut AppState, app_id: String, path: &str) {
    s.send(Command::OpenInApp {
        app_id,
        worktree: path.into(),
    });
}

/// Category tiles.
fn paint_app_icon(p: &egui::Painter, t: &ThemeTokens, center: egui::Pos2, app: &DetectedApp) {
    let r = Rect::from_center_size(center, Vec2::splat(22.0));
    if app_icons::paint(p, r, &app.id) {
        return;
    }
    let (bg, fg) = match app.category {
        AppCategory::Editor => (t.c.selected_bg, t.c.tool_read),
        AppCategory::Ide => (t.c.toolbar_active, t.c.badge_plan),
        AppCategory::Terminal => (t.c.terminal_bg, t.c.tool_bash),
        AppCategory::FileManager => (t.c.hover_bg_subtle, t.c.badge_done),
    };
    p.rect_filled(r, radius(t.radii.md), bg);
    icons::paint(
        p,
        Rect::from_center_size(center, Vec2::splat(14.0)),
        app.category.glyph(),
        fg,
    );
}

fn row(
    ui: &mut Ui,
    t: &ThemeTokens,
    text: &str,
    app: Option<&DetectedApp>,
    glyph: &str,
) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
    if resp.hovered() || resp.has_focus() {
        ui.painter()
            .rect_filled(r, radius(t.radii.md), t.c.hover_bg);
    }
    let center = r.left_center() + vec2(19., 0.);
    if let Some(app) = app {
        paint_app_icon(ui.painter(), t, center, app);
    } else {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(center, Vec2::splat(14.)),
            glyph,
            t.c.text_muted,
        );
    }
    let g = truncated(
        ui,
        text,
        sans(13., Weight::Regular),
        t.c.text_primary,
        (r.width() - 49.).max(1.),
    );
    ui.painter().galley(
        r.left_center() + vec2(38., -g.size().y / 2.),
        g,
        t.c.text_primary,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn list(ui: &mut Ui, t: &ThemeTokens, apps: &[&DetectedApp], picked: &mut Option<String>) {
    for app in apps {
        if row(ui, t, &app.name, Some(app), "").clicked() {
            *picked = Some(app.id.clone());
            ui.close();
        }
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, path: &str) {
    apps::ensure_detected(s);
    let primary = primary(s);
    let (rect, _) = ui.allocate_exact_size(vec2(38.0 + 28.0 + 2.0, 30.0), Sense::hover());
    let p = ui.painter().clone();
    // Split button: `--chat-input-bg`, 1px `--divider`, radius-lg.
    p.rect(
        rect,
        radius(t.radii.lg),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    let prim = Rect::from_min_size(rect.min + vec2(1.0, 1.0), vec2(38.0, 28.0));
    let menu = Rect::from_min_size(pos2(prim.right(), prim.top()), vec2(28.0, 28.0));
    let prim_resp = ui
        .interact(
            prim,
            ui.scope_id().with("open-in-primary"),
            if primary.is_some() {
                Sense::click()
            } else {
                Sense::hover()
            },
        )
        .on_hover_cursor(if primary.is_some() {
            egui::CursorIcon::PointingHand
        } else {
            egui::CursorIcon::Default
        })
        .on_hover_text(primary.map_or_else(
            || tr("chat", "workspace_actions_no_apps").to_owned(),
            |a| tf("chat", "workspace_actions_open_in", &[("app", &a.name)]),
        ));
    let menu_resp = ui
        .interact(menu, ui.scope_id().with("open-in-menu"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr("chat", "workspace_actions_menu"));
    let r = t.radii.lg.round() as u8 - 1;
    if prim_resp.hovered() {
        p.rect_filled(
            prim,
            egui::CornerRadius {
                nw: r,
                sw: r,
                ne: 0,
                se: 0,
            },
            t.c.hover_bg,
        );
    }
    if menu_resp.hovered() {
        p.rect_filled(
            menu,
            egui::CornerRadius {
                nw: 0,
                sw: 0,
                ne: r,
                se: r,
            },
            t.c.hover_bg,
        );
    }
    p.vline(
        menu.left() + 0.5,
        menu.y_range(),
        Stroke::new(1.0, t.c.divider),
    );
    if let Some(app) = primary {
        paint_app_icon(&p, t, prim.center(), app);
    } else {
        icons::paint(
            &p,
            Rect::from_center_size(prim.center(), Vec2::splat(14.)),
            "folder-open",
            t.c.text_faint,
        );
    }
    let chev = if menu_resp.hovered() {
        t.c.text_primary
    } else {
        t.c.text_muted
    };
    icons::paint(
        &p,
        Rect::from_center_size(menu.center(), Vec2::splat(14.0)),
        "chevron-down",
        chev,
    );
    let mut picked = primary
        .filter(|_| prim_resp.clicked())
        .map(|a| a.id.clone());
    let mut copy = false;
    let frame = egui::Frame::NONE
        .inner_margin(8.)
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1., t.c.sidebar_border))
        .corner_radius(radius(t.radii.lg))
        .shadow(t.shadow_lg.to_egui());
    egui::Popup::menu(&menu_resp)
        .align(egui::RectAlign::BOTTOM_END)
        .gap(8.)
        .frame(frame)
        .width(224.)
        .show(|ui| {
            ui.set_width(206.);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (shown, more) = apps::menu(s);
            let height = (ui.ctx().content_rect().height() - 112.).max(48.);
            egui::ScrollArea::vertical()
                .id_salt("workspace-apps")
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    list(ui, t, &shown, &mut picked);
                    if !more.is_empty() {
                        let resp = row(ui, t, tr("chat", "workspace_actions_more"), None, "more");
                        icons::paint(
                            ui.painter(),
                            Rect::from_center_size(
                                resp.rect.right_center() - vec2(14., 0.),
                                Vec2::splat(14.),
                            ),
                            "chevron-right",
                            t.c.text_dim,
                        );
                        use egui::containers::menu::{MenuState, SubMenu};
                        // Escape dismisses More before the outer menu. A
                        // stationary pointer must not immediately reopen it.
                        let closed = resp.id.with("dismissed");
                        let expanded = MenuState::from_ui(ui, |m, _| {
                            m.open_item == Some(SubMenu::id_from_widget_id(resp.id))
                        });
                        if expanded
                            && ui.input_mut(|i| {
                                i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)
                            })
                        {
                            MenuState::from_ui(ui, |m, _| m.open_item = None);
                            ui.data_mut(|d| d.insert_temp(closed, true));
                            resp.request_focus();
                            return;
                        }
                        if !resp.hovered()
                            || resp.clicked()
                            || ui.input(|i| i.key_pressed(egui::Key::ArrowRight))
                        {
                            ui.data_mut(|d| d.remove::<bool>(closed));
                        }
                        if ui.data(|d| d.get_temp::<bool>(closed)).unwrap_or_default() {
                            return;
                        }
                        SubMenu::new().show(ui, &resp, |ui| {
                            ui.set_width(206.);
                            ui.spacing_mut().item_spacing = Vec2::ZERO;
                            egui::ScrollArea::vertical()
                                .max_height(height)
                                .show(ui, |ui| list(ui, t, &more, &mut picked));
                        });
                    }
                });
            ui.add_space(4.);
            ui.separator();
            ui.add_space(4.);
            copy = row(
                ui,
                t,
                tr("chat", "workspace_actions_copy_path"),
                None,
                "copy",
            )
            .clicked();
        });
    if let Some(app) = picked {
        open(s, app, path);
    }
    if copy {
        ui.ctx().copy_text(path.into());
        s.toasts.push(
            crate::backend::ToastKind::Success,
            tr("chat", "workspace_actions_copied_path"),
        );
    }
}
