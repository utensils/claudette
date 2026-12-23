//! Tests for `env_panel`.

use super::*;

fn src(
    enabled: bool,
    unavailable: bool,
    error: Option<&str>,
    detected: bool,
    cached: bool,
) -> EnvSourceInfo {
    EnvSourceInfo {
        plugin_name: "env-x".into(),
        display_name: "x".into(),
        detected,
        enabled,
        unavailable,
        vars_contributed: 2,
        cached,
        evaluated_at_ms: 0,
        error: error.map(str::to_string),
    }
}

#[test]
fn bundled_providers_keep_their_slots_and_others_hash_stably() {
    assert_eq!(category_slot("env-direnv"), 'a');
    assert_eq!(category_slot("env-mise"), 'b');
    assert_eq!(category_slot("env-nix-devshell"), 'c');
    assert_eq!(category_slot("env-dotenv"), 'd');
    // FNV-1a 32-bit, as `hashName` computes it.
    let h = |s: &str| {
        let mut h: u32 = 0x811c_9dc5;
        for b in s.encode_utf16() {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
        h
    };
    for name in ["env-asdf", "env-custom", "my-provider", "ünïcode"] {
        let slot = category_slot(name);
        assert!(('e'..='h').contains(&slot), "{name} → {slot}");
        assert_eq!(slot, ['e', 'f', 'g', 'h'][(h(name) % 4) as usize]);
        assert_eq!(slot, category_slot(name), "stable");
    }
    assert_eq!(h(""), 0x811c_9dc5);
    assert_eq!(h("a"), 0xe40c_292c, "FNV-1a reference vector");
}

#[test]
fn state_badges_follow_the_react_precedence() {
    assert_eq!(
        state_badge_key(&src(true, true, Some("x"), true, true)),
        "env_panel_state_not_installed"
    );
    assert_eq!(
        state_badge_key(&src(false, false, Some("x"), true, true)),
        "env_panel_state_disabled"
    );
    assert_eq!(
        state_badge_key(&src(true, false, Some("x"), true, true)),
        "env_panel_state_error"
    );
    assert_eq!(
        state_badge_key(&src(true, false, None, false, true)),
        "env_panel_state_not_detected"
    );
    assert_eq!(
        state_badge_key(&src(true, false, None, true, true)),
        "env_panel_state_cached"
    );
    assert_eq!(
        state_badge_key(&src(true, false, None, true, false)),
        "env_panel_state_fresh"
    );
}

#[test]
fn unavailable_tooltips_name_the_tool() {
    assert_eq!(
        unavailable_tooltip("env-mise"),
        "Install `mise` and restart Claudette to enable this provider."
    );
    assert!(unavailable_tooltip("env-other").starts_with("The required CLI"));
}

#[test]
fn relative_time_buckets() {
    let now = 10_000_000_000u128;
    assert_eq!(relative_time(0, now), "");
    assert_eq!(relative_time(now - 1_000, now), "just now");
    assert_eq!(relative_time(now - 42_000, now), "42s ago");
    assert_eq!(relative_time(now - 5 * 60_000, now), "5m ago");
    assert_eq!(relative_time(now - 3 * 3_600_000, now), "3h ago");
    assert!(relative_time(now - 3 * 86_400_000, now).contains('/'));
}

#[test]
fn placeholders_keep_enabled_plugins_and_the_disabled_set() {
    let p = |name: &str, enabled: bool| EnvPluginInfo {
        name: name.into(),
        display_name: name.trim_start_matches("env-").into(),
        enabled,
        settings_schema: Vec::new(),
        setting_values: HashMap::new(),
    };
    let rows = placeholder_rows(
        &[
            p("env-direnv", true),
            p("env-mise", true),
            p("env-off", false),
        ],
        &["env-mise".into()],
    );
    assert_eq!(rows.len(), 2);
    assert!(rows[0].enabled);
    assert!(!rows[1].enabled);
}

#[test]
fn updates_fill_rows_without_clobbering_a_resolve() {
    let mut s = AppState::default();
    apply_update(
        &mut s,
        Update::EnvSources {
            repo_id: "r".into(),
            result: Ok(vec![src(true, false, None, true, false)]),
        },
    );
    apply_update(
        &mut s,
        Update::EnvPlaceholders {
            repo_id: "r".into(),
            plugins: Vec::new(),
            disabled: Vec::new(),
        },
    );
    assert_eq!(
        s.settings_ui.workspace.env["r"]
            .sources
            .as_ref()
            .unwrap()
            .len(),
        1
    );
    apply_update(
        &mut s,
        Update::EnvToggleFailed {
            repo_id: "r".into(),
            plugin: "env-x".into(),
            enabled: false,
        },
    );
    assert!(!s.settings_ui.workspace.env["r"].sources.as_ref().unwrap()[0].enabled);
}
#[test]
fn env_actions_wrap_only_when_the_status_needs_the_space() {
    let ctx = egui::Context::default();
    let themes = crate::theme::ThemeRegistry::load();
    let t = themes.get(crate::theme::DEFAULT_DARK);
    ctx.set_fonts(crate::theme::fonts::definitions());
    ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &t));
    let mut row = src(true, false, Some("file is blocked"), true, false);
    row.plugin_name = "env-direnv".into();
    row.display_name = "direnv".into();
    for width in [760., 270., 760.] {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 200.))),
                ..Default::default()
            },
            |ui| {
                ui.spacing_mut().item_spacing.y = 0.;
                source_row(
                    ui,
                    &t,
                    &mut EnvPanelState::default(),
                    "r",
                    &row,
                    0,
                    &mut vec![],
                );
            },
        );
        output.textures_delta.clear();
        let label = |name: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    egui::Shape::Text(text) if text.galley.job.text == name => {
                        Some(text.galley.rect.translate(text.pos.to_vec2()))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {name} at {width}"))
        };
        let badge = label("ERROR");
        let resolve = label("Resolve…");
        let details = label("Details");
        assert!(resolve.right() < details.left() && details.right() < width - 40.);
        assert!(!badge.intersects(resolve));
        if width > 300. {
            assert!(
                (badge.center().y - resolve.center().y).abs() < 2.,
                "{badge:?} {resolve:?}"
            );
        } else {
            assert!(badge.bottom() < resolve.top(), "{badge:?} {resolve:?}");
        }
    }
}
