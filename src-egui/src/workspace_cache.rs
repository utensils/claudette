//! Drop everything the UI holds for a workspace that is gone (deleted,
//! removed with its repository, or archived with "delete branch on
//! archive"), so a long session's retained memory falls back once the
//! workload ends: chat sessions and their transcripts, composers, live and
//! failed turns, interactive prompts, subagent runs, editor buffers, file
//! tabs and tree state, the diff / checkpoint panes, terminals and the
//! docked document pane.
//!
//! Keyed state of other workspaces is untouched.

use std::collections::HashSet;

use crate::state::{AppState, View};

/// Chat session ids that belong to `workspace_id`, from every place the UI
/// learns about them (the session list, live turns, pending prompts).
fn session_ids(s: &AppState, workspace_id: &str) -> HashSet<String> {
    let mut ids: HashSet<String> = s
        .sessions
        .get(workspace_id)
        .into_iter()
        .flatten()
        .map(|c| c.id.clone())
        .collect();
    ids.extend(
        s.live
            .iter()
            .filter(|(_, l)| l.workspace_id == workspace_id)
            .map(|(id, _)| id.clone()),
    );
    ids.extend(
        s.agents
            .prompts
            .iter()
            .filter(|(_, list)| list.iter().any(|p| p.workspace_id == workspace_id))
            .map(|(id, _)| id.clone()),
    );
    if let Some(active) = s.active_session.get(workspace_id) {
        ids.insert(active.clone());
    }
    ids
}

/// Close the workspace's terminals; they reload from `terminal_tabs` if
/// the workspace comes back (restore).
pub fn close_terminals(s: &mut AppState, workspace_id: &str) {
    let ids: Vec<i64> = s
        .terminals
        .workspace_tabs(workspace_id)
        .iter()
        .map(|t| t.tab.id)
        .collect();
    for id in ids {
        s.terminals.remove_tab(workspace_id, id);
    }
    s.terminals
        .jobs
        .retain(|job| job.workspace_id != workspace_id);
    s.terminals.transcripts.remove(workspace_id);
    s.terminals.loaded.remove(workspace_id);
    s.terminals.db_tabs.remove(workspace_id);
}

/// Purge every cache keyed by the workspace or its chat sessions.
pub fn evict(s: &mut AppState, workspace_id: &str) {
    s.setup.remove_workspace(workspace_id);
    let sessions = session_ids(s, workspace_id);
    for cs in &sessions {
        s.transcripts.remove(cs);
        s.composers.remove(cs);
        s.live.remove(cs);
        s.failed_turns.remove(cs);
        if let Some(prompts) = s.agents.prompts.remove(cs) {
            for p in prompts {
                s.agents.forms.remove(&p.info.tool_use_id);
            }
        }
        s.agents.subagents.remove(cs);
        s.agents.cards.remove(cs);
        s.agents.children.remove(cs);
        s.agents.session_dirs.remove(cs);
        s.agents.context_tokens.remove(cs);
        s.agents.harness.remove(cs);
        s.agents.remote_controls.remove(cs);
        s.agents.slash_registry.forget_session(cs);
        s.documents.refs.remove(cs);
        s.documents.held.remove(cs);
    }
    s.sessions.remove(workspace_id);
    s.recent_sessions.remove(workspace_id);
    s.active_session.remove(workspace_id);
    s.last_messages.remove(workspace_id);
    s.pr.remove(workspace_id);
    s.unseen_done.remove(workspace_id);
    s.panes.remove(workspace_id);
    s.file_lists.remove(workspace_id);
    s.changes.remove(workspace_id);
    s.expanded_dirs.remove(workspace_id);
    s.selected_file.remove(workspace_id);
    s.file_filter.remove(workspace_id);
    s.explorer.remove(workspace_id);
    s.tasks.forget(workspace_id);
    s.file_tabs.remove(workspace_id);
    s.tabs.remove(workspace_id);
    s.docs.retain(|(ws, _), _| ws != workspace_id);
    s.agents.slash.remove(workspace_id);
    s.agents.slash_registry.forget_workspace(workspace_id);
    if s.documents.pane_for(workspace_id).is_some() {
        s.documents.pane = None;
    }
    close_terminals(s, workspace_id);
}

/// Coming back to the Dashboard from another view: no transcript or file
/// block is on screen there, so drop the rich blocks' decoded textures and
/// reads (`ui::blocks::loader::trim`), so retained memory falls back after
/// a workload. A docked document pane keeps its pinned version's resources.
/// Returns whether a trim ran.
pub fn trim_on_dashboard(ctx: &egui::Context, s: &AppState, prev: View) -> bool {
    if s.view != View::Dashboard || prev == View::Dashboard {
        return false;
    }
    let dropped = crate::ui::blocks::loader::trim(ctx, s.documents.pane.is_some());
    if dropped > 0 {
        tracing::debug!(target: "claudette::egui", dropped, "trimmed rich-block loads");
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{PromptInfo, PromptKind};
    use crate::state::tests_support::session;
    use crate::state::{FileList, LiveTurn, Pane, Transcript};

    fn fill(s: &mut AppState, ws: &str, cs: &str) {
        s.sessions.insert(ws.into(), vec![session(cs, ws)]);
        s.active_session.insert(ws.into(), cs.into());
        s.transcripts.insert(cs.into(), Transcript::default());
        s.composer(cs).text = "draft".into();
        s.live.insert(cs.into(), LiveTurn::new(ws.into()));
        s.failed_turns.insert(cs.into(), "e".into());
        s.agents.add_prompt(
            ws.into(),
            cs.into(),
            PromptInfo {
                tool_use_id: format!("tu-{cs}"),
                tool_name: "AskUserQuestion".into(),
                input: serde_json::Value::Null,
                kind: PromptKind::Question,
                via_mcp: false,
            },
        );
        s.agents
            .forms
            .insert(format!("tu-{cs}"), Default::default());
        s.agents
            .context_tokens
            .insert(cs.into(), crate::backend::turn::usage::Context::new(1));
        s.agents.slash.insert(ws.into(), Vec::new());
        s.panes.insert(ws.into(), Pane::Chat);
        s.file_lists.insert(ws.into(), FileList::default());
        s.changes.insert(ws.into(), Default::default());
        s.expanded_dirs
            .insert(ws.into(), ["src".to_string()].into());
        s.selected_file.insert(ws.into(), "a.rs".into());
        s.file_filter.insert(ws.into(), "a".into());
        s.file_tabs.insert(ws.into(), vec!["a.rs".into()]);
        s.docs.insert(
            crate::editor::key(ws, "a.rs"),
            crate::editor::Doc::new(ws, "a.rs"),
        );
        s.unseen_done.insert(ws.into());
    }

    #[test]
    fn evict_purges_one_workspace_and_keeps_the_others() {
        let mut s = AppState::default();
        fill(&mut s, "gone", "cs-gone");
        fill(&mut s, "kept", "cs-kept");
        for cs in ["cs-gone", "cs-kept"] {
            s.agents
                .cards
                .entry(cs.into())
                .or_default()
                .insert("same-tool".into(), Default::default());
        }
        evict(&mut s, "gone");

        assert!(s.agents.card("cs-kept", "same-tool").is_some());
        assert!(!s.sessions.contains_key("gone"));
        assert!(!s.active_session.contains_key("gone"));
        for cs_map in [
            s.transcripts.contains_key("cs-gone"),
            s.composers.contains_key("cs-gone"),
            s.live.contains_key("cs-gone"),
            s.failed_turns.contains_key("cs-gone"),
            s.agents.prompts.contains_key("cs-gone"),
            s.agents.forms.contains_key("tu-cs-gone"),
            s.agents.context_tokens.contains_key("cs-gone"),
            s.agents.cards.contains_key("cs-gone"),
        ] {
            assert!(!cs_map, "a session cache survived");
        }
        for ws_map in [
            s.panes.contains_key("gone"),
            s.file_lists.contains_key("gone"),
            s.changes.contains_key("gone"),
            s.expanded_dirs.contains_key("gone"),
            s.selected_file.contains_key("gone"),
            s.file_filter.contains_key("gone"),
            s.file_tabs.contains_key("gone"),
            s.agents.slash.contains_key("gone"),
            s.unseen_done.contains("gone"),
        ] {
            assert!(!ws_map, "a workspace cache survived");
        }
        assert!(!s.docs.keys().any(|(ws, _)| ws == "gone"));

        // The other workspace is intact.
        assert!(s.sessions.contains_key("kept"));
        assert_eq!(s.composers["cs-kept"].text, "draft");
        assert!(s.live.contains_key("cs-kept"));
        assert!(s.agents.forms.contains_key("tu-cs-kept"));
        assert!(s.docs.contains_key(&crate::editor::key("kept", "a.rs")));
        assert!(s.file_tabs.contains_key("kept"));
    }

    #[test]
    fn trim_on_dashboard_runs_only_on_the_way_back() {
        let ctx = egui::Context::default();
        let mut s = AppState {
            view: View::Dashboard,
            ..AppState::default()
        };
        assert!(
            !trim_on_dashboard(&ctx, &s, View::Dashboard),
            "idle dashboard"
        );
        assert!(trim_on_dashboard(&ctx, &s, View::Workspace));
        assert!(trim_on_dashboard(&ctx, &s, View::Settings));
        s.view = View::Workspace;
        assert!(
            !trim_on_dashboard(&ctx, &s, View::Dashboard),
            "leaving the dashboard"
        );
    }
}
