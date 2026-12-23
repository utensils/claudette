//! Row and card facts the sidebar and dashboard share: running time, the PR
//! tag, status tooltips and shortcut-carrying titles.

use std::time::{Duration, Instant};

use crate::backend::PrSummary;
use crate::format::format_elapsed_compact;
use crate::i18n::{t, tf, try_t};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::ui::agent_status::AgentState;
use crate::views::settings::sections::workspace::hotkeys::{Platform, binding_parts};

/// When the workspace's latest running turn began (`promptStartTime`).
fn running_since(s: &AppState, workspace_id: &str) -> Option<Instant> {
    s.live
        .values()
        .filter(|l| l.workspace_id == workspace_id)
        .map(|l| l.started)
        .max()
}

/// The running time to show, asking for a repaint when it next changes.
pub fn elapsed(ctx: &egui::Context, s: &AppState, workspace_id: &str) -> Option<String> {
    let secs = running_since(s, workspace_id)?.elapsed().as_secs();
    ctx.request_repaint_after(Duration::from_secs(1));
    Some(format_elapsed_compact(secs))
}

pub fn compacting(s: &AppState, workspace_id: &str) -> bool {
    s.live
        .values()
        .any(|l| l.workspace_id == workspace_id && l.compacting)
}

/// The status glyph's tooltip in a sidebar row.
pub fn glyph_hint(state: AgentState, compacting: bool, archived: bool) -> &'static str {
    let key = match state {
        _ if archived => "status_archived_title",
        AgentState::NeedsYou => "status_badge_ask_title",
        AgentState::Plan => "status_badge_plan_title",
        AgentState::Done => "status_badge_completed_title",
        AgentState::Running if compacting => "status_compacting",
        AgentState::Running => "status_running",
        AgentState::Stopped => "status_stopped",
        AgentState::Idle => "status_idle",
        AgentState::Sleeping => "workspace_sleeping",
    };
    t("sidebar", key)
}

pub struct PrTag {
    pub glyph: &'static str,
    /// Only a failing check on a PR still in review is red.
    pub failing: bool,
    pub title: String,
}

/// `resolvePrTag`: nothing without a PR.
pub fn pr_tag(pr: &PrSummary) -> Option<PrTag> {
    let state = match pr.state.as_deref()? {
        "open" if pr.draft => "draft",
        other => other,
    };
    let glyph = match state {
        "merged" => "merge",
        "closed" => "pr-closed",
        "draft" => "pr-draft",
        _ => "pull-request",
    };
    let ci = pr.ci_status.as_deref();
    let label = try_t("common", &format!("pr_state_{state}")).unwrap_or(state);
    let title = match ci {
        Some(ci) => {
            let ci = try_t("common", &format!("ci_state_{ci}")).unwrap_or(ci);
            tf(
                "common",
                "pr_status_title_ci",
                &[("state", &label), ("ci", &ci)],
            )
        }
        None => tf("common", "pr_status_title", &[("state", &label)]),
    };
    Some(PrTag {
        glyph,
        failing: matches!(state, "open" | "draft") && ci == Some("failure"),
        title,
    })
}

/// The bound keys of a catalogue action, formatted for display.
pub fn keys(s: &AppState, action: &str) -> Option<String> {
    let binding = s.os.keymap.effective_of(action)?;
    let mac = Platform::current() == Platform::Mac;
    Some(binding_parts(Some(binding), mac).join(if mac { "" } else { "+" }))
}

/// `tooltipWithHotkey`: the label alone when the action is unbound.
pub fn title_with_keys(s: &AppState, label: &str, action: &str) -> String {
    match keys(s, action) {
        Some(k) => format!("{label} ({k})"),
        None => label.to_owned(),
    }
}

/// The shortcut of `action` over its panel toggle while the modifier is held.
pub fn toggle_badge(
    ui: &egui::Ui,
    s: &AppState,
    t: &ThemeTokens,
    button: egui::Rect,
    action: &str,
) {
    if let Some(keys) = keys(s, action) {
        crate::ui::shortcut_badge::over(ui, t, button, &keys);
    }
}

/// The right sidebar's toggle, with its shortcut in the tooltip and badge.
pub fn right_sidebar_toggle(ui: &mut egui::Ui, s: &mut AppState, t: &ThemeTokens) {
    let action = "global.toggle-right-sidebar";
    let tip = title_with_keys(s, crate::i18n::t("common", "panel_toggle_changes"), action);
    let resp = crate::ui::chrome::panel_toggle(ui, t, "rail", &tip, s.right_open);
    toggle_badge(ui, s, t, resp.rect, action);
    if resp.clicked() {
        s.act(crate::state::Action::ToggleRight);
    }
}

/// The 1-based jump hint of row `index`; none past nine or when unbound.
pub fn jump_hint(s: &AppState, index: usize, key: &'static str) -> Option<String> {
    let number = index.checked_add(1).filter(|n| *n <= 9)?;
    let keys = keys(s, &format!("global.jump-to-project-{number}"))?;
    let label = tf("sidebar", key, &[("number", &number)]);
    Some(format!("{label} ({keys})"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::LiveTurn;

    #[test]
    fn elapsed_follows_the_latest_live_turn() {
        let mut s = AppState::default();
        let ctx = egui::Context::default();
        assert_eq!(elapsed(&ctx, &s, "w"), None);
        let mut old = LiveTurn::new("w".into());
        old.started -= Duration::from_secs(600);
        s.live.insert("a".into(), old);
        assert_eq!(elapsed(&ctx, &s, "w").as_deref(), Some("10m"));
        let mut new = LiveTurn::new("w".into());
        new.started -= Duration::from_secs(5);
        new.compacting = true;
        s.live.insert("b".into(), new);
        assert_eq!(elapsed(&ctx, &s, "w").as_deref(), Some("5s"));
        assert!(compacting(&s, "w") && !compacting(&s, "other"));
        assert_eq!(
            glyph_hint(AgentState::Running, true, false),
            "Compacting context…"
        );
        assert_eq!(glyph_hint(AgentState::Idle, false, true), "Archived");
    }

    #[test]
    fn pr_tag_names_state_and_ci_and_reddens_only_reviews() {
        let pr = |state: &str, draft, ci: &str| PrSummary {
            state: Some(state.into()),
            draft,
            ci_status: Some(ci.into()),
            ..Default::default()
        };
        let tag = pr_tag(&pr("open", false, "failure")).unwrap();
        assert_eq!(
            (tag.glyph, tag.failing, tag.title.as_str()),
            ("pull-request", true, "PR: open, CI: failure")
        );
        assert_eq!(
            pr_tag(&pr("open", true, "pending")).unwrap().glyph,
            "pr-draft"
        );
        assert!(!pr_tag(&pr("merged", false, "failure")).unwrap().failing);
        assert!(pr_tag(&PrSummary::default()).is_none());
    }

    #[test]
    fn titles_follow_rebound_shortcuts() {
        let mut s = AppState::default();
        let id = "global.toggle-right-sidebar";
        assert_eq!(title_with_keys(&s, "Changes", "nope"), "Changes");
        s.os.keymap = crate::keymap::Keymap::from_settings(&std::collections::HashMap::from([(
            format!("keybinding:{id}"),
            "mod+alt+k".to_string(),
        )]));
        let title = title_with_keys(&s, "Changes", id);
        assert!(title.ends_with("K)") || title.ends_with("k)"), "{title}");
    }
}
