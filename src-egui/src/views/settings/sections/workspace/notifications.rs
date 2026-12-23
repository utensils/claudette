//! Interface › Notifications and sounds:
//! sound source, the OpenPeon pack picker, volume, mute, factory subagent
//! notifications, per-event sounds with preview, and the notification
//! command with Test.
//!
//! The OpenPeon registry browser (install, update,
//! uninstall) is `sound_packs`.

use claudette::model::cesp::InstalledPack;
use egui::{Id, Sense, Stroke, Ui, pos2, vec2};

use super::{Cmd, kit, send};
use crate::backend::settings::workspace::Update;
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::settings::registry::{default_of, is_key_modified};
use crate::views::settings::widgets::{
    self, INPUT_H, INPUT_MIN_W, Row, galley, row, select, select_width,
};

/// `SOUND_EVENTS`: setting key, CESP category, label, description.
pub const SOUND_EVENTS: [(&str, &str, &str, &str); 5] = [
    (
        "notification_sound_ask",
        "input.required",
        "notifications_sound_ask_label",
        "notifications_sound_ask_desc",
    ),
    (
        "notification_sound_plan",
        "task.acknowledge",
        "notifications_sound_plan_label",
        "notifications_sound_plan_desc",
    ),
    (
        "notification_sound_finished",
        "task.complete",
        "notifications_sound_finished_label",
        "notifications_sound_finished_desc",
    ),
    (
        "notification_sound_error",
        "task.error",
        "notifications_sound_error_label",
        "notifications_sound_error_desc",
    ),
    (
        "notification_sound_session_start",
        "session.start",
        "notifications_sound_session_start_label",
        "notifications_sound_session_start_desc",
    ),
];

#[derive(Debug, Default)]
pub struct NotificationsState {
    pub requested: bool,
    pub sounds: Option<Vec<String>>,
    pub packs: Vec<InstalledPack>,
    pub packs_loaded: bool,
    /// The slider while dragging (0..=100); `None` follows the setting.
    pub volume_drag: Option<u32>,
    pub command: String,
    pub error: Option<String>,
    pub browser: super::sound_packs::Browser,
}

/// `resolveSound`: per-event, then the global sound, then the legacy
/// on/off switch.
pub fn resolve_sound(settings: &std::collections::HashMap<String, String>, key: &str) -> String {
    let get = |k: &str| settings.get(k).filter(|v| !v.is_empty());
    if let Some(v) = get(key) {
        return v.clone();
    }
    if let Some(v) = get("notification_sound") {
        return v.clone();
    }
    if settings.get("audio_notifications").map(String::as_str) == Some("false") {
        return "None".into();
    }
    "Default".into()
}

/// `cesp_volume` as the slider's percent (clamped 0..=1, rounded).
pub fn volume_percent(raw: Option<&str>) -> u32 {
    raw.and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map(|v| (v.clamp(0.0, 1.0) * 100.0).round() as u32)
        .unwrap_or(100)
}

/// The stored form of a slider percent (`toFixed(2)`).
pub fn volume_setting(percent: u32) -> String {
    format!("{:.2}", percent as f64 / 100.0)
}

/// The active pack the effect in React settles on: kept when installed,
/// else the first installed pack, else none.
pub fn settle_active_pack(active: &str, installed: &[InstalledPack]) -> Option<String> {
    match installed.first() {
        None => (!active.is_empty()).then(String::new),
        Some(first) => (!installed.iter().any(|p| p.name == active)).then(|| first.name.clone()),
    }
}

pub fn apply_update(s: &mut AppState, u: Update) {
    let n = &mut s.settings_ui.workspace.notifications;
    match u {
        Update::Sounds(list) => n.sounds = Some(list),
        Update::Packs(packs) => {
            n.packs = packs;
            n.packs_loaded = true;
            let active = s
                .settings
                .get("cesp_active_pack")
                .cloned()
                .unwrap_or_default();
            if let Some(next) =
                settle_active_pack(&active, &s.settings_ui.workspace.notifications.packs)
            {
                s.set_setting("cesp_active_pack", next);
            }
        }
        Update::SoundError(e) => n.error = Some(e),
        u @ (Update::PeonRegistry(_) | Update::PeonDone { .. }) => {
            super::sound_packs::apply_update(&mut n.browser, u)
        }
        _ => {}
    }
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

fn get<'a>(s: &'a AppState, key: &str) -> &'a str {
    s.settings.get(key).map(String::as_str).unwrap_or("")
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    if !s.settings_ui.workspace.notifications.requested {
        s.settings_ui.workspace.notifications.requested = true;
        send(s, Cmd::LoadSounds);
    }
    widgets::section_title(ui, t_, st("nav_notifications_sounds"));

    // 1. Sound source.
    let openpeon = get(s, "sound_source") == "openpeon";
    let source = if openpeon { "openpeon" } else { "system" };
    let mut pick = None;
    let rw = kit::RADIO_HEIGHT;
    let w1 = galley(
        ui,
        st("notifications_system_sounds"),
        sans(13.0, Weight::Regular),
        t_.c.text_primary,
    )
    .size()
    .x + 22.0;
    let w2 = galley(
        ui,
        st("notifications_openpeon"),
        sans(13.0, Weight::Regular),
        t_.c.text_primary,
    )
    .size()
    .x + 22.0;
    let out = row(
        ui,
        t_,
        Row::new("sound-source", st("notifications_sound_source"))
            .desc(st("notifications_sound_source_desc"))
            .modified(is_key_modified("sound_source", Some(source)))
            .control(w1.max(w2), 2.0 * rw),
        |ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                if kit::radio(
                    ui,
                    t_,
                    !openpeon,
                    st("notifications_system_sounds"),
                    None,
                    true,
                )
                .clicked()
                {
                    pick = Some("system");
                }
                if kit::radio(ui, t_, openpeon, st("notifications_openpeon"), None, true).clicked()
                {
                    pick = Some("openpeon");
                }
            });
        },
    );
    if out.reset {
        pick = Some(default_of("sound_source"));
    }
    if let Some(v) = pick
        && v != source
    {
        s.set_setting("sound_source", v);
    }

    // 2. Mode block: the empty-state card or the active pack picker.
    let has_packs = !s.settings_ui.workspace.notifications.packs.is_empty();
    if openpeon && !has_packs {
        empty_pack_card(ui, s, cx);
    } else if openpeon {
        active_pack_row(ui, s, cx);
    }
    if openpeon && s.settings_ui.workspace.notifications.browser.open {
        super::sound_packs::show(ui, s, cx);
    }

    // 3. Volume.
    let stored = volume_percent(s.settings.get("cesp_volume").map(String::as_str));
    let n = &mut s.settings_ui.workspace.notifications;
    let mut vol = n.volume_drag.unwrap_or(stored);
    let pct_w = 36.0;
    let mut commit = false;
    let out = row(
        ui,
        t_,
        Row::new("sound-volume", st("notifications_volume"))
            .desc(st("notifications_volume_desc"))
            .modified(is_key_modified("cesp_volume", Some(&volume_setting(vol))))
            .control(140.0 + 8.0 + pct_w, 20.0),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - pct_w - 8.).clamp(1., 140.);
            let (changed, committed) = crate::views::settings::a11y::next(
                ui,
                egui::accesskit::Role::Slider,
                st("notifications_volume_aria"),
                |ui| kit::slider(ui, t_, Id::unique("cesp-volume"), &mut vol, width),
            );
            let r = ui.allocate_exact_size(vec2(pct_w, 20.0), Sense::hover()).0;
            let g = galley(
                ui,
                &format!("{vol}%"),
                sans(13.0, Weight::Regular),
                t_.c.text_dim,
            );
            ui.painter().galley(
                pos2(r.right() - g.size().x, r.center().y - g.size().y / 2.0),
                g,
                t_.c.text_dim,
            );
            if changed {
                n.volume_drag = Some(vol);
            }
            commit = committed;
        },
    );
    if commit {
        n.volume_drag = None;
        s.set_setting("cesp_volume", volume_setting(vol));
    }
    if out.reset {
        s.settings_ui.workspace.notifications.volume_drag = None;
        s.set_setting("cesp_volume", default_of("cesp_volume"));
    }

    // 4. Mute, 4b. factory subagent notifications.
    super::toggle_row(
        ui,
        s,
        cx,
        "sound-mute",
        "cesp_muted",
        st("notifications_mute"),
        st("notifications_mute_desc"),
    );
    super::toggle_row(
        ui,
        s,
        cx,
        "factory-subagent-notifications",
        "factory_subagent_notifications",
        st("notifications_factory_subagent"),
        st("notifications_factory_subagent_desc"),
    );

    // 5. Event sounds.
    event_sounds(ui, s, cx, openpeon, has_packs);

    if let Some(e) = &s.settings_ui.workspace.notifications.error {
        widgets::error_line(ui, t_, e);
    }

    // 6. Notification command + Test.
    command_row(ui, s, cx);
}

fn empty_pack_card(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let c = &t.c;
    ui.add_space(8.);
    let w = ui.available_width();
    let inner = (w - 50.).max(1.);
    let title = widgets::galley_wrapped(
        ui,
        st("notifications_no_packs_title"),
        sans(14., Weight::Medium),
        c.text_primary,
        inner,
        22.,
    );
    let sub = widgets::galley_wrapped(
        ui,
        st("notifications_no_packs_sub"),
        sans(13., Weight::Regular),
        c.text_dim,
        inner,
        20.,
    );
    let action = widgets::galley_wrapped(
        ui,
        st("notifications_browse_packs"),
        sans(13., Weight::Medium),
        c.purple_text,
        (inner - 28.).max(1.),
        20.,
    );
    // The entire .emptyStateCard is a single keyboard-accessible button.
    let size = vec2(
        w,
        42. + title.size().y + 8. + sub.size().y + 12. + action.size().y + 12.,
    );
    let (r, resp) = ui.allocate_exact_size(size, Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let (fill, border) = if resp.hovered() {
        (c.purple_bg_hover, c.purple_border_hover)
    } else {
        (c.purple_bg, c.purple_border)
    };
    let p = ui.painter();
    p.rect(
        r,
        radius(t.radii.lg),
        fill,
        Stroke::new(1., border),
        egui::StrokeKind::Inside,
    );
    let a = r.min + vec2(25., 21.);
    let b = a + vec2(0., title.size().y + 8.);
    let button = egui::Rect::from_min_size(
        b + vec2(0., sub.size().y + 12.),
        action.size() + vec2(28., 12.),
    );
    p.galley(a, title, c.text_primary);
    p.galley(b, sub, c.text_dim);
    let button_fill = if resp.hover_pos().is_some_and(|pos| button.contains(pos)) {
        c.purple_btn_bg_hover
    } else {
        c.purple_btn_bg
    };
    p.rect_filled(button, radius(t.radii.md), button_fill);
    p.galley(button.min + vec2(14., 6.), action, c.purple_text);
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(p, r, t.radii.lg, t);
    }
    if resp.clicked() {
        super::sound_packs::open(s);
    }
    ui.add_space(8.);
}

fn active_pack_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let packs = s.settings_ui.workspace.notifications.packs.clone();
    let active = get(s, "cesp_active_pack").to_string();
    let opts: Vec<(&str, &str)> = packs
        .iter()
        .map(|p| (p.name.as_str(), p.display_name.as_str()))
        .collect();
    let labels: Vec<&str> = opts.iter().map(|o| o.1).collect();
    let sw = select_width(ui, &labels);
    let more = st("notifications_browse_more");
    let mw = galley(ui, more, sans(13.0, Weight::Regular), t_.c.text_dim)
        .size()
        .x;
    let mut picked = None;
    let mut browse = false;
    row(
        ui,
        t_,
        Row::new("", st("notifications_active_pack"))
            .setting_row()
            .desc(st("notifications_active_pack_desc"))
            .control(sw + 8.0 + mw, INPUT_H),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let width = (ui.available_width() - mw - 8.).clamp(1., sw);
            picked = select(
                ui,
                t_,
                Id::unique("cesp-active-pack"),
                &active,
                &opts,
                width,
            )
            .map(str::to_string);
            browse = kit::link_btn(ui, more, 13.0, t_.c.text_dim, t_.c.text_primary).clicked();
        },
    );
    if let Some(p) = picked {
        s.set_setting("cesp_active_pack", p);
    }
    if browse {
        super::sound_packs::open(s);
    }
}

fn event_sounds(ui: &mut Ui, s: &mut AppState, cx: &Cx, openpeon: bool, has_packs: bool) {
    let t_ = cx.t;
    let no_packs = openpeon && !has_packs;
    let desc = if no_packs {
        st("notifications_event_sounds_desc_install")
    } else {
        st("notifications_event_sounds_desc_configure")
    };
    // NotificationsSettings: .settingRow with no divider and 4px bottom padding.
    ui.add_space(20.);
    for (line, weight, color, gap) in [
        (
            st("notifications_event_sounds"),
            Weight::Medium,
            t_.c.text_primary,
            2.,
        ),
        (desc, Weight::Regular, t_.c.text_muted, 4.),
    ] {
        let g = widgets::galley_wrapped(
            ui,
            line,
            sans(13., weight),
            color,
            ui.available_width(),
            20.,
        );
        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
        ui.painter().galley(r.min, g, color);
        ui.add_space(gap);
    }

    let available = s
        .settings_ui
        .workspace
        .notifications
        .sounds
        .clone()
        .unwrap_or_else(|| vec!["Default".into(), "None".into()]);
    let labels: Vec<String> = available
        .iter()
        .map(|v| match v.as_str() {
            "Default" => st("notifications_sound_default").to_string(),
            "None" => st("notifications_sound_none").to_string(),
            _ => v.clone(),
        })
        .collect();
    let opts: Vec<(&str, &str)> = available
        .iter()
        .map(String::as_str)
        .zip(labels.iter().map(String::as_str))
        .collect();
    let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let sw = select_width(ui, &label_refs);
    let muted = super::bool_setting(s, "cesp_muted");
    let active_pack = get(s, "cesp_active_pack").to_string();
    let volume = volume_percent(s.settings.get("cesp_volume").map(String::as_str));
    let pack_text = if no_packs {
        st("notifications_no_pack")
    } else {
        st("notifications_from_active_pack")
    };
    let reserve = if no_packs { 0. } else { 8. + kit::PLAY_W };
    let ctrl_w = if openpeon {
        galley(ui, pack_text, sans(13., Weight::Regular), t_.c.text_muted)
            .size()
            .x
    } else {
        sw
    } + reserve;
    for (key, category, label_key, desc_key) in SOUND_EVENTS {
        let current = resolve_sound(&s.settings, key);
        let label = st(label_key);
        let mut picked = None;
        let mut preview = false;
        ui.add_enabled_ui(!no_packs, |ui| {
            row(
                ui,
                t_,
                Row::new("", label)
                    .compact_setting_row()
                    .desc(st(desc_key))
                    .control(ctrl_w, 34.0),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let width = (ui.available_width() - reserve).max(1.);
                    if openpeon {
                        let g = crate::ui::primitives::truncated(
                            ui,
                            pack_text,
                            sans(13., Weight::Regular),
                            t_.c.text_muted,
                            width,
                        );
                        let (r, _) =
                            ui.allocate_exact_size(vec2(width, g.size().y), Sense::hover());
                        ui.painter().galley(r.min, g, t_.c.text_muted);
                    } else {
                        picked = select(
                            ui,
                            t_,
                            Id::unique(("event-sound", key)),
                            &current,
                            &opts,
                            width,
                        )
                        .map(str::to_string);
                    }
                    if !no_packs {
                        let enabled = !(openpeon && active_pack.is_empty());
                        let r =
                            kit::icon_btn(ui, t_, "", Some("play"), enabled, None).on_hover_text(
                                tf("settings", "notifications_preview", &[("label", &label)]),
                            );
                        crate::views::settings::a11y::button(
                            &r,
                            &tf(
                                "settings",
                                "notifications_preview_aria",
                                &[("label", &label)],
                            ),
                        );
                        preview = r.clicked();
                    }
                },
            );
        });
        if let Some(v) = picked {
            s.settings_ui.workspace.notifications.error = None;
            s.set_setting(key, v);
        }
        if preview && !muted {
            s.settings_ui.workspace.notifications.error = None;
            if openpeon {
                if !active_pack.is_empty() {
                    send(
                        s,
                        Cmd::PreviewPack {
                            pack: active_pack.clone(),
                            category: category.into(),
                        },
                    );
                }
            } else {
                send(
                    s,
                    Cmd::PlaySound {
                        sound: current,
                        volume: volume as f64 / 100.0,
                    },
                );
            }
        }
    }
}

fn command_row(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t_ = cx.t;
    let key = "notification_command";
    let id = Id::unique("notification-command");
    if !ui.memory(|m| m.has_focus(id)) {
        s.settings_ui.workspace.notifications.command = get(s, key).to_string();
    }
    let n = &mut s.settings_ui.workspace.notifications;
    let reserve = 8. + kit::PLAY_W;
    let mut blur = false;
    let mut test = false;
    let can_test = !n.command.trim().is_empty();
    let out = row(
        ui,
        t_,
        Row::new("notification-command", st("notifications_command"))
            .desc(st("notifications_command_desc"))
            .modified(is_key_modified(key, Some(&n.command)))
            .control(INPUT_MIN_W + reserve, 34.0),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            blur = widgets::text_field(
                ui,
                t_,
                id,
                &mut n.command,
                st("notifications_command_placeholder"),
                (ui.available_width() - reserve).clamp(1., INPUT_MIN_W),
            )
            .lost_focus();
            test = kit::icon_btn(ui, t_, "", Some("play"), can_test, None)
                .on_hover_text(st("notifications_test_command"))
                .clicked();
        },
    );
    if blur || test {
        let v = s.settings_ui.workspace.notifications.command.clone();
        s.settings_ui.workspace.notifications.error = None;
        s.set_setting(key, v.clone());
        if test {
            send(s, Cmd::TestNotificationCommand(v));
        }
    }
    if out.reset {
        s.settings_ui.workspace.notifications.command.clear();
        s.set_setting(key, default_of(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn sound_previews_fit_each_row_at_regular_and_stacked_widths() {
        use crate::theme::{self, ThemeRegistry};
        use egui::{Pos2, Rect, Vec2};
        let ctx = egui::Context::default();
        ctx.set_fonts(theme::fonts::definitions());
        let themes = ThemeRegistry::load();
        let tokens = themes.get(theme::DEFAULT_LIGHT);
        ctx.global_style_mut(|st| theme::visuals::apply(st, &tokens));
        let cx = Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.0,
            },
            themes: &themes,
            appearance: &theme::Appearance::default(),
            db_path: std::path::Path::new(""),
            version: "0.30.0",
        };
        let mut s = AppState::default();
        s.settings.insert("cesp_active_pack".into(), "tones".into());
        for (width, pack) in [(760., true), (760., false), (165., true), (165., false)] {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1800.))),
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    event_sounds(ui, &mut s, &cx, pack, pack);
                },
            );
            out.textures_delta.clear();
            let buttons: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|shape| match &shape.shape {
                    egui::Shape::Rect(r) if r.rect.height() == 34. && r.rect.width() < 50. => {
                        Some(r.rect)
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(buttons.len(), SOUND_EVENTS.len());
            for (i, button) in buttons.iter().enumerate() {
                assert!(
                    button.right() <= width + 0.5,
                    "{button:?} exceeds {width}, pack={pack}"
                );
                assert_eq!(button.size(), vec2(36., 34.));
                if width == 760. {
                    assert!((button.right() - width).abs() <= 0.5);
                    assert_eq!(button.top(), 66. + 10. + 63. * i as f32);
                }
            }
        }
    }

    fn pack(name: &str) -> InstalledPack {
        InstalledPack {
            name: name.into(),
            display_name: name.to_uppercase(),
            version: "1".into(),
            categories: Vec::new(),
            sound_count: 1,
            installed_ref: None,
            update_available: false,
        }
    }

    #[test]
    fn resolve_sound_falls_back_like_react() {
        let mut m = HashMap::new();
        assert_eq!(resolve_sound(&m, "notification_sound_ask"), "Default");
        m.insert("audio_notifications".to_string(), "false".to_string());
        assert_eq!(resolve_sound(&m, "notification_sound_ask"), "None");
        m.insert("notification_sound".into(), "Glass".into());
        assert_eq!(resolve_sound(&m, "notification_sound_ask"), "Glass");
        m.insert("notification_sound_ask".into(), "Ping".into());
        assert_eq!(resolve_sound(&m, "notification_sound_ask"), "Ping");
        assert_eq!(resolve_sound(&m, "notification_sound_plan"), "Glass");
    }

    #[test]
    fn volume_round_trips_through_the_setting() {
        assert_eq!(volume_percent(None), 100);
        assert_eq!(volume_percent(Some("0.456")), 46);
        assert_eq!(volume_percent(Some("7")), 100);
        assert_eq!(volume_percent(Some("-1")), 0);
        assert_eq!(volume_percent(Some("nope")), 100);
        assert_eq!(volume_setting(46), "0.46");
        assert_eq!(volume_setting(100), "1.00");
        assert!(!is_key_modified("cesp_volume", Some(&volume_setting(100))));
    }

    #[test]
    fn active_pack_settles_on_an_installed_pack() {
        assert_eq!(settle_active_pack("", &[]), None);
        assert_eq!(settle_active_pack("gone", &[]), Some(String::new()));
        assert_eq!(settle_active_pack("b", &[pack("a"), pack("b")]), None);
        assert_eq!(
            settle_active_pack("gone", &[pack("a"), pack("b")]),
            Some("a".into())
        );
    }
}
