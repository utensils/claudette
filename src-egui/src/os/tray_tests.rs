use claudette::model::WorkspaceStatus;

use super::*;
use crate::backend::{PromptInfo, PromptKind};
use crate::os::fixtures::{repository, workspace};
use crate::state::LiveTurn;

fn state() -> AppState {
    let mut archived = workspace("w3", "r1", "old");
    archived.status = WorkspaceStatus::Archived;
    AppState {
        repos: vec![repository("r2", "zeta", 1), repository("r1", "alpha", 0)],
        workspaces: vec![
            workspace("w1", "r1", "one"),
            workspace("w2", "r2", "two"),
            archived,
        ],
        ..Default::default()
    }
}

fn prompt(id: &str, kind: PromptKind) -> PromptInfo {
    PromptInfo {
        tool_use_id: id.into(),
        tool_name: "AskUserQuestion".into(),
        input: serde_json::json!({}),
        kind,
        via_mcp: false,
    }
}

fn labels(m: &TrayModel) -> Vec<String> {
    m.items
        .iter()
        .map(|i| match i {
            TrayItem::Header { label } => format!("# {label}"),
            TrayItem::Workspace { label, .. } => label.clone(),
            TrayItem::Action { id, .. } => (*id).to_string(),
            TrayItem::Separator => "---".into(),
        })
        .collect()
}

#[test]
fn lists_active_workspaces_by_repo_order_then_actions() {
    let m = model(&state());
    assert_eq!(
        labels(&m),
        [
            "# alpha",
            "  one  ○ Idle",
            "# zeta",
            "  two  ○ Idle",
            "---",
            ID_DASHBOARD,
            ID_SETTINGS,
            ID_SHOW,
            "---",
            ID_QUIT,
        ]
    );
    assert_eq!(m.tooltip, "Claudette — All idle");
    assert_eq!((m.attention, m.running), (0, 0));
}

#[test]
fn attention_and_running_markers_and_tooltip() {
    let mut s = state();
    s.live.insert("cs-run".into(), LiveTurn::new("w2".into()));
    let m = model(&s);
    assert!(labels(&m).contains(&"  two  ● Running".to_string()));
    assert_eq!(m.tooltip, "Claudette — 1 agent running");

    s.agents.add_prompt(
        "w1".into(),
        "cs-ask".into(),
        prompt("t1", PromptKind::Question),
    );
    s.agents.add_prompt(
        "w2".into(),
        "cs-plan".into(),
        prompt("t2", PromptKind::Plan),
    );
    let m = model(&s);
    let l = labels(&m);
    assert!(l.contains(&"  one  ❓ Needs Input".to_string()));
    // A plan outranks running for the row (`workspace_state`).
    assert!(l.contains(&"  two  ℹ️ Needs Input".to_string()));
    assert_eq!(m.attention, 2);
    assert_eq!(m.tooltip, "Claudette — 2 agents need input");
}

#[test]
fn empty_state_still_has_actions() {
    let m = model(&AppState::default());
    assert_eq!(
        labels(&m),
        [ID_DASHBOARD, ID_SETTINGS, ID_SHOW, "---", ID_QUIT]
    );
}

#[test]
fn style_and_enabled_settings() {
    let mut s = state();
    assert!(enabled(&s));
    s.settings.insert("tray_enabled".into(), "false".into());
    assert!(!enabled(&s));
    s.settings.insert("tray_icon_style".into(), "color".into());
    assert_eq!(model(&s).style, IconStyle::Color);
    assert_eq!(IconStyle::from_setting(Some("bogus")), IconStyle::Auto);
    let (_, template) = IconStyle::Auto.icon();
    assert_eq!(template, cfg!(target_os = "macos"));
    assert!(!IconStyle::Dark.icon().1);
}

#[test]
fn every_icon_decodes_to_rgba() {
    for style in [
        IconStyle::Auto,
        IconStyle::Light,
        IconStyle::Dark,
        IconStyle::Color,
    ] {
        let (rgba, w, h) = decode_rgba(style.icon().0).expect("decodes");
        assert_eq!((w, h), (44, 44));
        assert_eq!(rgba.len(), 44 * 44 * 4);
        assert!(
            rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0),
            "{style:?} is blank"
        );
    }
}

#[test]
fn clicks_parse_back() {
    assert_eq!(
        parse_click("tray:ws:abc"),
        Some(TrayClick::Workspace("abc".into()))
    );
    assert_eq!(parse_click(ID_QUIT), Some(TrayClick::Quit));
    assert_eq!(parse_click(ID_SHOW), Some(TrayClick::Show));
    assert_eq!(parse_click("menu:zoom-in"), None);
}

#[test]
fn clicking_a_workspace_in_the_tray_drops_its_badge_until_a_new_prompt() {
    let mut s = state();
    s.agents.add_prompt(
        "w1".into(),
        "cs-ask".into(),
        prompt("t1", PromptKind::Question),
    );
    assert_eq!(model(&s).attention, 1);
    crate::os::run_tray(&mut s, TrayClick::Workspace("w1".into()));
    let m = model(&s);
    assert_eq!(m.attention, 0);
    assert!(labels(&m).contains(&"  one  ○ Idle".to_string()));

    s.agents
        .add_prompt("w1".into(), "cs-ask".into(), prompt("t2", PromptKind::Plan));
    assert_eq!(model(&s).attention, 1);
}
