//! The OpenPeon registry browser: search and
//! language filter, then a card per pack with Install, or Update /
//! Uninstall when installed. Opened from "Browse sound packs" / "Browse
//! more" in Notifications.

use claudette::model::cesp::{InstalledPack, RegistryPack};
use egui::{Id, Stroke, Ui, vec2};

use super::{Cmd, kit, send};
use crate::backend::settings::workspace::Update;
use crate::backend::settings::workspace::peon;
use crate::i18n::{t, tf, word};
use crate::state::AppState;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;
use crate::views::Cx;
use crate::views::settings::widgets::{self, select, select_width};

#[derive(Debug, Default)]
pub struct Browser {
    pub open: bool,
    /// `None` while loading.
    pub registry: Option<Result<Vec<RegistryPack>, String>>,
    pub search: String,
    pub language: String,
    loading: bool,
    reset_scroll: bool,
    // Invalidate on catalog, size, scale, language or install state changes.
    geometry: Option<Id>,
    heights: std::collections::HashMap<String, f32>,
    pub busy: Option<String>,
    pub error: Option<String>,
}

fn st(k: &'static str) -> &'static str {
    t("settings", k)
}

/// React remounts SoundPackBrowser on each open. Refresh release refs
/// and filters, reusing an in-flight request on a quick close/reopen.
pub fn open(s: &mut AppState) {
    let b = &mut s.settings_ui.workspace.notifications.browser;
    if b.open {
        return;
    }
    b.open = true;
    b.reset_scroll = true;
    b.search.clear();
    b.language = "all".into();
    b.error = None;
    if !b.loading {
        b.loading = true;
        b.registry = None;
        send(s, Cmd::PeonRegistry);
    }
}

pub fn apply_update(b: &mut Browser, u: Update) {
    match u {
        Update::PeonRegistry(r) => {
            b.loading = false;
            b.heights.clear();
            b.registry = Some(r);
        }
        Update::PeonDone { name, result } => {
            if b.busy.as_deref() == Some(name.as_str()) {
                b.busy = None;
            }
            b.heights.remove(&name);
            b.error = result.err();
        }
        _ => {}
    }
}

/// `languageLabel`: the language's name in the interface language, else its code.
pub fn language_label(code: &str) -> String {
    /// The order of the names in `sound_pack_languages`.
    const CODES: [&str; 15] = [
        "en", "es", "fr", "de", "it", "pt", "ja", "ko", "zh", "ru", "ar", "nl", "pl", "sv", "tr",
    ];
    if code == "multi" {
        return st("sound_pack_language_multi").to_string();
    }
    CODES
        .iter()
        .position(|c| *c == code)
        .and_then(|i| word!("settings", "sound_pack_languages").split('|').nth(i))
        .map_or_else(|| code.to_uppercase(), str::to_string)
}

/// The registry row header + the browser body.
pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    ui.add_space(20.);
    let close_label = st("notifications_sound_registry_close");
    let close_w = kit::icon_btn_width(ui, close_label, false);
    let w = ui.available_width();
    let mut close = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 16.;
        ui.vertical(|ui| {
            ui.set_width((w - close_w - 16.).max(1.));
            ui.spacing_mut().item_spacing.y = 2.;
            kit::hint(
                ui,
                st("notifications_sound_registry"),
                13.,
                t.c.text_primary,
            );
            kit::hint(
                ui,
                st("notifications_sound_registry_desc"),
                13.,
                t.c.text_muted,
            );
        });
        close = kit::icon_btn(ui, t, close_label, None, true, None).clicked();
    });
    let n = &mut s.settings_ui.workspace.notifications;
    let b = &mut n.browser;
    if close {
        b.open = false;
        return;
    }
    ui.add_space(20.);
    let registry = match &b.registry {
        None => {
            kit::hint(ui, st("sound_pack_loading"), 13.0, t.c.text_dim);
            return;
        }
        Some(Err(e)) => {
            widgets::error_line(ui, t, e);
            return;
        }
        Some(Ok(r)) => r,
    };
    if b.language.is_empty() {
        b.language = "all".into();
    }
    let mut langs: Vec<&str> = registry
        .iter()
        .filter_map(|p| p.language.as_deref())
        .collect();
    langs.sort_unstable();
    langs.dedup();
    langs.sort_by_cached_key(|c| language_label(c));
    let labels: Vec<String> = langs.iter().map(|c| language_label(c)).collect();
    let mut opts: Vec<(&str, &str)> = vec![("all", st("sound_pack_all_languages"))];
    opts.extend(langs.into_iter().zip(labels.iter().map(String::as_str)));
    let sw = select_width(ui, &opts.iter().map(|o| o.1).collect::<Vec<_>>());
    let count = |shown: usize| {
        tf(
            "settings",
            "sound_pack_count",
            &[("shown", &shown), ("total", &registry.len())],
        )
    };
    let count_w = widgets::galley(
        ui,
        &count(registry.len()),
        sans(12., Weight::Regular),
        t.c.text_dim,
    )
    .size()
    .x;
    let inline = w >= 216. + 12. + sw;
    let count_fits = w >= 216. + 12. + sw + 16. + count_w;
    let layout = if inline {
        egui::Layout::left_to_right(egui::Align::Center)
    } else {
        egui::Layout::top_down(egui::Align::Min)
    };
    let filtered = ui
        .scope_builder(
            egui::UiBuilder::new()
                .layout(layout)
                .max_rect(egui::Rect::from_min_size(ui.cursor().min, vec2(w, 26.))),
            |ui| {
                ui.spacing_mut().item_spacing = vec2(12., 12.);
                b.reset_scroll |= widgets::text_field(
                    ui,
                    t,
                    Id::unique("sound-pack-search"),
                    &mut b.search,
                    st("sound_pack_search_placeholder"),
                    216_f32.min(w),
                )
                .changed();
                if let Some(l) =
                    select(ui, t, Id::unique("sound-pack-lang"), &b.language, &opts, sw)
                {
                    b.reset_scroll |= b.language != l;
                    b.language = l.to_owned();
                }
                let matches = peon::filter(registry, &b.search, &b.language);
                if count_fits {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new(count(matches.len()))
                                .font(sans(12., Weight::Regular))
                                .color(t.c.text_dim),
                        );
                    });
                }
                matches
            },
        )
        .inner;
    if !count_fits {
        ui.add_space(16.);
        kit::hint(ui, &count(filtered.len()), 12., t.c.text_dim);
    }
    if let Some(e) = &b.error {
        widgets::error_line(ui, t, e);
    }
    ui.add_space(24.);
    if filtered.is_empty() {
        let k = if registry.is_empty() {
            "sound_pack_none_in_registry"
        } else {
            "sound_pack_none_match"
        };
        kit::hint(ui, st(k), 13., t.c.text_dim);
        return;
    }
    let mut act = None;
    let mut draw = |ui: &mut Ui| {
        ui.set_width((ui.available_width() - 4.).max(1.));
        ui.spacing_mut().item_spacing.y = 0.;
        let key = Id::unique((
            ui.available_width().to_bits(),
            ui.pixels_per_point().to_bits(),
            ui.ctx().content_rect().width() <= 960.,
            crate::i18n::language(),
        ));
        if b.geometry != Some(key) {
            b.geometry = Some(key);
            b.heights.clear();
        }
        for (index, pack) in filtered.iter().enumerate() {
            if index != 0 {
                ui.add_space(12.);
            }
            let start = ui.cursor().min;
            if let Some(&height) = b.heights.get(&pack.name)
                && !ui.is_rect_visible(egui::Rect::from_min_size(
                    start,
                    vec2(ui.available_width(), height),
                ))
            {
                ui.add_space(height);
                ui.skip_ahead_auto_ids(1);
                continue;
            }
            ui.push_id(&pack.name, |ui| {
                if let Some(c) = pack_card(ui, cx, pack, &n.packs, b.busy.as_deref()) {
                    act = Some(c);
                }
            });
            let height = ui.cursor().min.y - start.y;
            if b.heights.get(&pack.name) != Some(&height) {
                b.heights.insert(pack.name.clone(), height);
            }
        }
    };
    // Keep the page scrollable when there isn't room for a nested list.
    if ui.ctx().content_rect().height() < 680. {
        ui.scope(&mut draw);
    } else {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("sound-packs")
            .min_scrolled_height(180.)
            .max_height(480.);
        if std::mem::take(&mut b.reset_scroll) {
            scroll = scroll.vertical_scroll_offset(0.);
        }
        scroll.show(ui, draw);
    }
    if let Some(c) = act {
        let name = match &c {
            Cmd::PeonInstall(p) => p.name.clone(),
            Cmd::PeonDelete(n) => n.clone(),
            _ => unreachable!(),
        };
        b.heights.remove(&name);
        b.busy = Some(name);
        b.error = None;
        send(s, c);
    }
}

fn pack_card(
    ui: &mut Ui,
    cx: &Cx,
    pack: &RegistryPack,
    installed: &[InstalledPack],
    busy: Option<&str>,
) -> Option<Cmd> {
    let t_ = cx.t;
    let mine = installed.iter().find(|p| p.name == pack.name);
    let has_update = peon::has_update(mine, pack);
    let is_busy = busy == Some(pack.name.as_str());
    let mut out = None;
    let mut actions = Vec::with_capacity(2);
    let action = |ready, busy| if is_busy { st(busy) } else { st(ready) };
    if mine.is_some() {
        if has_update {
            actions.push((action("sound_pack_update", "sound_pack_updating"), false));
        }
        actions.push((action("sound_pack_uninstall", "sound_pack_removing"), true));
    } else {
        actions.push((action("sound_pack_install", "sound_pack_installing"), false));
    }
    let action_w = actions
        .iter()
        .map(|(text, _)| kit::icon_btn_width(ui, text, false))
        .sum::<f32>()
        + 8. * (actions.len() - 1) as f32;
    let w = (ui.available_width() - 34.).max(1.);
    let stack = ui.ctx().content_rect().width() <= 960. || w < action_w + 16. + 220.;
    egui::Frame::NONE
        .fill(crate::ui::primitives::lerp_color(
            t_.c.app_bg,
            t_.c.sidebar_bg,
            0.78,
        ))
        .stroke(Stroke::new(1., t_.c.divider))
        .corner_radius(radius(10.))
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(w);
            ui.spacing_mut().item_spacing = vec2(16., 16.);
            let body = |ui: &mut Ui| {
                ui.set_width(if stack { w } else { w - action_w - 16. });
                ui.spacing_mut().item_spacing.y = 0.;
                let width = ui.available_width();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 8.);
                    let link = egui::Label::new(
                        egui::RichText::new(&pack.display_name)
                            .font(sans(13., Weight::Medium))
                            .color(t_.c.text_primary),
                    )
                    .wrap()
                    .sense(egui::Sense::click());
                    if ui
                        .add(link)
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                    {
                        ui.ctx()
                            .open_url(egui::OpenUrl::new_tab(peon::pack_page_url(&pack.name)));
                    }
                    for badge in [
                        mine.map(|_| st("sound_pack_badge_installed")),
                        has_update.then(|| st("sound_pack_badge_update")),
                        Some(&pack.source_ref),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        let label = badge.to_uppercase();
                        let g = crate::ui::primitives::truncated(
                            ui,
                            &label,
                            sans(11., Weight::Regular),
                            t_.c.text_dim,
                            width - 16.,
                        );
                        let (r, response) = ui
                            .allocate_exact_size(vec2(g.size().x + 16., 21.), egui::Sense::hover());
                        ui.painter().rect_filled(r, radius(10.5), t_.c.selected_bg);
                        if g.elided {
                            response.on_hover_text(badge);
                        }
                        ui.painter()
                            .galley(r.center() - g.size() / 2., g, t_.c.text_dim);
                    }
                });
                if let Some(d) = &pack.description {
                    kit::hint(ui, d, 13., t_.c.text_muted);
                }
                let mut meta = vec![
                    tf(
                        "settings",
                        "sound_pack_sound_count",
                        &[("count", &pack.sound_count)],
                    ),
                    peon::format_bytes(pack.total_size_bytes),
                ];
                if let Some(l) = &pack.language {
                    meta.push(language_label(l));
                }
                if !pack.categories.is_empty() {
                    meta.push(pack.categories.join(", "));
                }
                ui.add_space(6.);
                kit::hint(ui, &meta.join(" · "), 12., t_.c.text_dim);
            };
            let controls = |ui: &mut Ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8., 8.);
                    for (label, remove) in actions {
                        if kit::icon_btn(ui, t_, label, None, busy.is_none(), None).clicked() {
                            out = Some(if remove {
                                Cmd::PeonDelete(pack.name.clone())
                            } else {
                                Cmd::PeonInstall(Box::new(pack.clone()))
                            });
                        }
                    }
                });
            };
            if stack {
                ui.vertical(body);
                controls(ui);
            } else {
                ui.horizontal_top(|ui| {
                    ui.vertical(body);
                    ui.vertical(controls);
                });
            }
        });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Pos2, Rect, Vec2, vec2};

    #[test]
    fn pack_languages_are_named_in_the_interface_language() {
        for code in crate::i18n::SUPPORTED {
            crate::i18n::set_language(code);
            let names = t("settings", "sound_pack_languages").split('|').count();
            assert_eq!(names, 15, "{code}");
        }
        let read = |code| {
            crate::i18n::set_language(code);
            ["en", "de", "tr", "xx"].map(language_label)
        };
        assert_eq!(read("en"), ["English", "German", "Turkish", "XX"]);
        assert_eq!(read("fr"), ["anglais", "allemand", "turc", "XX"]);
        assert_eq!(read("de"), ["Englisch", "Deutsch", "Türkisch", "XX"]);
        crate::i18n::set_language("en");
    }

    #[test]
    fn reopening_fetches_current_versions_and_resets_filters() {
        let mut s = AppState::default();
        open(&mut s);
        let b = &mut s.settings_ui.workspace.notifications.browser;
        apply_update(b, Update::PeonRegistry(Ok(vec![])));
        b.reset_scroll = false;
        b.search = "stale".into();
        b.language = "de".into();
        b.open = false;
        open(&mut s);
        assert_eq!(s.outbox.len(), 2);
        let b = &s.settings_ui.workspace.notifications.browser;
        assert!(b.registry.is_none());
        assert!(b.search.is_empty());
        assert!(b.reset_scroll);
        assert_eq!(b.language, "all");
    }

    #[test]
    fn pack_filter_count_and_card_actions_fit_in_narrow_settings() {
        use crate::theme::{self, ThemeRegistry};
        let ctx = egui::Context::default();
        let themes = ThemeRegistry::load();
        let t = themes.get(theme::DEFAULT_LIGHT);
        ctx.set_fonts(theme::fonts::definitions());
        ctx.global_style_mut(|st| theme::visuals::apply(st, &t));
        let cx = Cx {
            t: &t,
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
        let n = &mut s.settings_ui.workspace.notifications;
        n.packs.push(InstalledPack {
            name: "bells".into(),
            display_name: "Mountain bells".into(),
            version: "1.0.0".into(),
            categories: vec![],
            sound_count: 2,
            installed_ref: Some("v1".into()),
            update_available: false,
        });
        n.browser.registry = Some(Ok(vec![RegistryPack {
            name: "bells".into(),
            display_name: "Mountain bells in the afternoon".into(),
            description: Some("Chimes".into()),
            language: Some("en".into()),
            source_repo: "local/bells".into(),
            source_ref: "v2".into(),
            source_path: ".".into(),
            categories: vec!["task.complete".into()],
            sound_count: 2,
            total_size_bytes: 1024,
        }]));
        for width in [286., 165., 760.] {
            let mut max = 0.;
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1500.))),
                    ..Default::default()
                },
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    show(ui, &mut s, &cx);
                    max = ui.min_rect().right();
                },
            );
            out.textures_delta.clear();
            assert!(max <= width + 0.5, "{max} exceeds {width}");
            for label in [
                st("sound_pack_update"),
                st("sound_pack_uninstall"),
                st("notifications_sound_registry_close"),
            ] {
                let visible = out.shapes.iter().any(|x| {
                    let egui::Shape::Text(q) = &x.shape else {
                        return false;
                    };
                    q.galley.job.text == label
                        && q.pos.x >= 0.
                        && q.pos.x + q.galley.size().x <= width + 0.5
                });
                assert!(visible, "{label} outside {width}");
            }
        }
    }
}
