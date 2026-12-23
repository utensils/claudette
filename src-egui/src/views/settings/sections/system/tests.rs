//! System sections: action paths and the pure helpers they render from.

use std::collections::HashMap;

use claudette::plugin_runtime::manifest::PluginKind;
use serde_json::{Value, json};

use super::*;
use crate::backend::Command;
use crate::backend::settings::system::Update;
use crate::backend::settings::system::apps::{AppCategory, DetectedApp};
use crate::backend::settings::system::plugins::PluginInfo;

fn saved(s: &AppState, key: &str) -> Vec<String> {
    s.outbox
        .iter()
        .filter_map(|c| match c {
            Command::SaveSetting { key: k, value } if k == key => Some(value.clone()),
            _ => None,
        })
        .collect()
}

// The only test in this module that touches the global language; it ends
// on English.
#[test]
fn language_action_persists_and_switches_the_ui() {
    let mut s = AppState::default();
    crate::i18n::set_language("en");
    let english = crate::i18n::t("settings", "general_language");

    apply(&mut s, Action::SetLanguage("ja".into()));
    assert_eq!(crate::i18n::language(), "ja");
    assert_eq!(s.settings.get("language").map(String::as_str), Some("ja"));
    assert_eq!(saved(&s, "language"), vec!["ja".to_string()]);
    assert_ne!(crate::i18n::t("settings", "general_language"), english);
    assert_eq!(
        crate::theme::fonts::CjkScript::for_language(crate::i18n::language()),
        Some(crate::theme::fonts::CjkScript::Japanese)
    );

    apply(&mut s, Action::SetLanguage("zh-CN".into()));
    assert_eq!(crate::i18n::language(), "zh-CN");

    // Unsupported codes persist as English (`isSupportedLanguage`).
    apply(&mut s, Action::SetLanguage("xx".into()));
    assert_eq!(crate::i18n::language(), "en");
    assert_eq!(s.settings.get("language").map(String::as_str), Some("en"));

    // The registry Reset path ends on the default too.
    apply(&mut s, Action::SetLanguage("fr".into()));
    crate::views::settings::reset_setting(&mut s, "language");
    assert_eq!(crate::i18n::language(), "en");
    assert_eq!(s.settings.get("language").map(String::as_str), Some("en"));
    assert_eq!(crate::i18n::t("settings", "general_language"), english);
}

#[test]
fn update_channel_action_only_stores_known_channels() {
    let mut s = AppState::default();
    apply(&mut s, Action::SetUpdateChannel("nightly".into()));
    assert_eq!(s.settings["update_channel"], "nightly");
    apply(&mut s, Action::SetUpdateChannel("bogus".into()));
    assert_eq!(s.settings["update_channel"], "stable");
}

fn app(id: &str, category: AppCategory) -> DetectedApp {
    DetectedApp {
        id: id.into(),
        name: id.to_uppercase(),
        category,
        detected_path: format!("/x/{id}"),
    }
}

#[test]
fn apps_menu_split_matches_workspace_apps_menu_ts() {
    let detected = vec![
        app("ghostty", AppCategory::Terminal),
        app("vscode", AppCategory::Editor),
        app("finder", AppCategory::FileManager),
        app("zed", AppCategory::Editor),
    ];
    // Unconfigured: everything shown in category order, detection order kept.
    let (shown, more) = apps::split_menu_apps(&detected, None);
    let ids: Vec<&str> = shown.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["vscode", "zed", "finder", "ghostty"]);
    assert!(more.is_empty());

    // Curated: its order, stale ids and duplicates dropped, rest under More.
    let curated: Vec<String> = ["ghostty", "gone", "vscode", "ghostty"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let (shown, more) = apps::split_menu_apps(&detected, Some(&curated));
    let ids: Vec<&str> = shown.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["ghostty", "vscode"]);
    let ids: Vec<&str> = more.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["zed", "finder"]);

    assert_eq!(
        apps::shown_ids(Some(r#"{"shown":["a",1,"b"]}"#)),
        Some(vec!["a".to_string(), "b".to_string()])
    );
    assert_eq!(apps::shown_ids(Some("{bad")), None);
    assert_eq!(apps::shown_ids(Some(r#"{"shown":null}"#)), None);
    assert_eq!(apps::shown_ids(None), None);
}

fn plugin(name: &str, kind: PluginKind, enabled: bool, cli: bool) -> PluginInfo {
    PluginInfo {
        name: name.into(),
        display_name: name.into(),
        version: "1.0.0".into(),
        description: String::new(),
        kind,
        required_clis: vec!["x".into()],
        cli_available: cli,
        enabled,
        settings_schema: Vec::new(),
        setting_values: HashMap::new(),
        extensions: Vec::new(),
    }
}

#[test]
fn plugin_rows_map_badges_details_and_groups() {
    let gh = plugin("github", PluginKind::Scm, true, true);
    let missing = plugin("gitlab", PluginKind::Scm, true, false);
    let off = plugin("env-mise", PluginKind::EnvProvider, false, false);
    let grammar = plugin("nix", PluginKind::LanguageGrammar, true, false);

    let l = plugins::row_look(&gh);
    assert!(!l.cli_issue && !l.has_details);
    assert_eq!(l.badge, "plugins_badge_loaded");
    let l = plugins::row_look(&missing);
    assert!(l.cli_issue && l.has_details);
    assert_eq!(l.badge, "plugins_badge_cli_missing");
    assert_eq!(plugins::row_look(&off).badge, "plugins_badge_disabled");
    // Grammar plugins never report a CLI issue.
    assert!(!plugins::row_look(&grammar).cli_issue);

    let list = vec![grammar.clone(), off.clone(), gh.clone(), missing.clone()];
    let groups = plugins::grouped(&list);
    let kinds: Vec<PluginKind> = groups.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        kinds,
        [
            PluginKind::Scm,
            PluginKind::EnvProvider,
            PluginKind::LanguageGrammar
        ]
    );
    assert_eq!(groups[0].1.len(), 2);
    assert!(plugins::grouped(&[]).is_empty());
}

#[test]
fn plugin_number_settings_round_trip_like_the_input() {
    assert_eq!(plugins::number_value(""), None);
    assert_eq!(plugins::number_value(" 300 "), Some(json!(300)));
    assert_eq!(plugins::number_value("2.5"), Some(json!(2.5)));
    assert_eq!(plugins::number_value("abc"), Some(json!("abc")));
    assert_eq!(plugins::number_display(&json!(120)), "120");
    assert_eq!(plugins::number_display(&json!(120.0)), "120");
    assert_eq!(plugins::number_display(&json!(2.5)), "2.5");
    assert_eq!(plugins::number_display(&json!("45")), "45");
    assert_eq!(plugins::number_display(&json!("x")), "");
    assert_eq!(plugins::number_display(&Value::Null), "");
}

#[test]
fn backend_updates_land_in_section_state() {
    let mut s = AppState::default();
    apply_update(
        &mut s,
        Update::Plugins {
            lua: Ok(vec![plugin("github", PluginKind::Scm, true, true)]),
            builtins: Err("db locked".into()),
        },
    );
    let st = &s.settings_ui.system.plugins;
    assert!(matches!(&st.lua, Some(Ok(v)) if v.len() == 1));
    assert!(matches!(&st.builtins, Some(Err(e)) if e == "db locked"));

    apply_update(
        &mut s,
        Update::Apps(vec![app("vscode", AppCategory::Editor)]),
    );
    assert_eq!(
        s.settings_ui.system.apps.detected.as_ref().unwrap().len(),
        1
    );

    apply_update(&mut s, Update::WorktreeDirPicked("/tmp/wt".into()));
    assert_eq!(s.settings["worktree_base_dir"], "/tmp/wt");
    assert_eq!(saved(&s, "worktree_base_dir"), vec!["/tmp/wt".to_string()]);

    // A CLI install result asks for a fresh status.
    s.outbox.clear();
    apply_update(&mut s, Update::CliInstalled(Err("nope".into())));
    assert_eq!(s.settings_ui.system.cli.error.as_deref(), Some("nope"));
    assert!(s.outbox.iter().any(|c| matches!(
        c,
        Command::Settings(crate::backend::settings::SettingsCmd::System(
            crate::backend::settings::system::Cmd::CliStatus
        ))
    )));
}

#[test]
fn community_uninstall_clears_the_plugins_local_settings() {
    let mut s = AppState::default();
    s.settings
        .insert("plugin:fancy:enabled".into(), "false".into());
    s.settings
        .insert("plugin:other:enabled".into(), "false".into());
    apply(
        &mut s,
        Action::CommunityUninstall {
            kind: "plugin:scm".into(),
            ident: "fancy".into(),
        },
    );
    assert!(!s.settings.contains_key("plugin:fancy:enabled"));
    assert!(s.settings.contains_key("plugin:other:enabled"));
    assert_eq!(
        s.settings_ui.system.community.busy.as_deref(),
        Some("plugin:scm:fancy")
    );
}

#[test]
fn help_and_diagnostics_helpers() {
    assert_eq!(help::release_tag_for("0.30.0"), "v0.30.0");
    assert_eq!(help::release_tag_for("0.31.0-dev.4.gabc"), "nightly");
    assert_eq!(diagnostics::validate_log_level(" debug ").unwrap(), "debug");
    assert_eq!(diagnostics::validate_log_level("").unwrap(), "");
    assert!(diagnostics::validate_log_level("a=b=c[").is_err());
    assert_eq!(community::format_date("not a date"), "not a date");
    assert!(community::format_date("2026-01-02T03:04:05Z").starts_with("2026-01-0"));
}

/// Headless frames of every section with populated state: layout must
/// not panic (unknown glyphs debug-assert) and must not spawn anything
/// (loads only queue commands in the outbox).
#[test]
fn sections_render_headless() {
    use crate::backend::settings::system::cli::CliStatus;
    use crate::backend::settings::system::community::{Installed, PendingReconsent};
    use crate::backend::settings::system::plugins::BuiltinInfo;
    use claudette::plugin_runtime::manifest::{PluginSettingField, SelectOption};

    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    let themes = crate::theme::ThemeRegistry::load();
    let tokens = themes.get(crate::theme::DEFAULT_DARK);
    ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &tokens));
    let appearance = crate::theme::Appearance::default();
    let db = std::path::PathBuf::new();
    let cx = Cx {
        t: &tokens,
        chrome: crate::ui::panel_header::Chrome {
            mac_overlay: false,
            left_sidebar_open: true,
            zoom: 1.0,
        },
        themes: &themes,
        appearance: &appearance,
        db_path: &db,
        version: "0.30.0",
    };

    let mut s = AppState::default();
    let st = &mut s.settings_ui.system;
    st.apps.detected = Some(vec![
        app("vscode", AppCategory::Editor),
        app("finder", AppCategory::FileManager),
        app("ghostty", AppCategory::Terminal),
    ]);
    st.cli.status = Some(CliStatus {
        bundled_path: None,
        target_path: "/tmp/bin/claudette".into(),
        installed_current: false,
        installed_stale: true,
        target_dir_on_path: false,
    });
    let mut env = plugin("env-direnv", PluginKind::EnvProvider, true, false);
    env.settings_schema = vec![
        PluginSettingField::Number {
            key: "timeout".into(),
            label: "Timeout".into(),
            description: Some("Seconds".into()),
            default: Some(120.0),
            min: None,
            max: None,
            step: None,
            unit: Some("seconds".into()),
        },
        PluginSettingField::Boolean {
            key: "trust".into(),
            label: "Trust".into(),
            description: None,
            default: false,
        },
        PluginSettingField::Text {
            key: "path".into(),
            label: "Path".into(),
            description: None,
            default: None,
            placeholder: Some(".env".into()),
        },
        PluginSettingField::Select {
            key: "mode".into(),
            label: "Mode".into(),
            description: None,
            default: Some("a".into()),
            options: vec![SelectOption {
                value: "a".into(),
                label: "A".into(),
            }],
        },
    ];
    let mut grammar = plugin("nix", PluginKind::LanguageGrammar, true, true);
    grammar.extensions = vec![".nix".into()];
    st.plugins.lua = Some(Ok(vec![
        plugin("github", PluginKind::Scm, true, true),
        env,
        grammar,
    ]));
    st.plugins.builtins = Some(Ok(vec![BuiltinInfo {
        name: "send_to_user".into(),
        title: "Agent Attachments".into(),
        description: "x".into(),
        enabled: true,
    }]));
    st.plugins.expanded = ["env-direnv", "nix", "builtin:send_to_user"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    st.community.installed = Some(vec![Installed {
        kind: "theme".into(),
        ident: "dusk".into(),
        display_name: "Dusk".into(),
        version: "1.0.0".into(),
        author: "a".into(),
        license: "MIT".into(),
        sha256: "0123456789abcdef".into(),
        installed_at: "2026-01-02T03:04:05Z".into(),
    }]);
    st.community.pending = vec![PendingReconsent {
        kind: "plugin:scm".into(),
        ident: "fancy".into(),
        display_name: "Fancy".into(),
        granted: Vec::new(),
        missing: vec!["fancy".into()],
    }];
    st.claude_plugins.plugins = Some(Err("claude not found".into()));

    for section in [
        "general",
        "apps",
        "cli",
        "plugins",
        "claude-code-plugins",
        "community",
        "help",
        "no-such-section",
    ] {
        for frame in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 1400.0),
                )),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| show(ui, &mut s, &cx, section));
            out.textures_delta.clear();
        }
    }
    // Opening sections queued their loads; nothing ran.
    assert!(s.outbox.iter().any(|c| matches!(
        c,
        Command::Settings(crate::backend::settings::SettingsCmd::System(
            crate::backend::settings::system::Cmd::LoadPlugins
        ))
    )));
}
