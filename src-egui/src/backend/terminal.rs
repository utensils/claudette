//! `terminal_tabs` persistence for the terminal tabs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use claudette::model::{TerminalTab, TerminalTabKind};

use super::{Event, ToastKind, Worker, with_db};

pub async fn load_tabs(w: &Worker, workspace_id: String) {
    let ws = workspace_id.clone();
    let result = with_db(w, move |db| {
        db.list_terminal_tabs_by_workspace(&ws)
            .map_err(|e| e.to_string())
    })
    .await;
    w.emitter.emit(Event::TerminalTabs {
        workspace_id,
        result,
    });
}

/// Insert a `Terminal N` row (lowest unused N), like `create_terminal_tab`.
pub async fn create_tab(w: &Worker, workspace_id: String) {
    let (ws, emitter) = (workspace_id.clone(), w.emitter.clone());
    let shown = Arc::new(AtomicBool::new(false));
    let placed = shown.clone();
    let result = with_db(w, move |db| {
        let row = |id, existing: &[TerminalTab]| new_tab_row(id, &ws, existing);
        // The terminal opens now; the disk takes tens of milliseconds.
        let show = |tab: TerminalTab| {
            placed.store(true, Ordering::Relaxed);
            emitter.emit(Event::TerminalTabCreated {
                workspace_id: tab.workspace_id.clone(),
                result: Ok(tab),
            });
        };
        db.insert_next_terminal_tab(&ws, row, show)
            .map_err(|e| e.to_string())
    })
    .await;
    match result {
        Ok(()) => {}
        // The shell runs, but the tab will not be there after a restart.
        Err(e) if shown.load(Ordering::Relaxed) => w
            .emitter
            .toast(ToastKind::Error, format!("Couldn't save the terminal: {e}")),
        Err(e) => w.emitter.emit(Event::TerminalTabCreated {
            workspace_id,
            result: Err(e),
        }),
    }
}

pub async fn reveal_setup(w: &Worker, ws: String, cs: String) {
    if let Ok(tab) = with_db(w, move |db| ensure_transcript(db, &ws, &cs)).await {
        w.emitter.emit(Event::SetupTerminal(Box::new(tab)));
    }
}

pub async fn open_transcript(w: &Worker, workspace_id: String, chat_session_id: String) {
    let ws = workspace_id.clone();
    let result = with_db(w, move |db| ensure_transcript(db, &ws, &chat_session_id)).await;
    w.emitter.emit(Event::TerminalTabCreated {
        workspace_id,
        result,
    });
}

pub(super) fn ensure_transcript(
    db: &claudette::db::Database,
    ws: &str,
    cs: &str,
) -> Result<TerminalTab, String> {
    let output = crate::terminal::transcript::path(ws)
        .ok_or("Invalid workspace id")?
        .to_string_lossy()
        .into_owned();
    if let Some(tab) = db
        .get_agent_shell_terminal_tab_by_workspace(ws)
        .map_err(|e| e.to_string())?
    {
        // Do not detach a running background task on a manual reveal.
        if (tab.agent_task_id.is_some() && tab.task_status.as_deref() == Some("running"))
            || (tab.agent_chat_session_id.as_deref() == Some(cs)
                && tab.output_path.as_deref() == Some(output.as_str()))
        {
            return Ok(tab);
        }
        db.update_agent_shell_terminal_tab_session(tab.id, cs, &output)
            .map_err(|e| e.to_string())?;
        return db
            .get_agent_shell_terminal_tab_by_workspace(ws)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "Transcript tab was closed".into());
    }
    let mut tab = new_tab_row(
        db.max_terminal_tab_id().map_err(|e| e.to_string())? + 1,
        ws,
        &[],
    );
    tab.title = claudette::db::CLAUDETTE_TERMINAL_TITLE.into();
    tab.kind = TerminalTabKind::AgentTask;
    tab.sort_order = -1;
    tab.agent_chat_session_id = Some(cs.into());
    tab.output_path = Some(output);
    db.insert_terminal_tab(&tab).map_err(|e| e.to_string())?;
    Ok(tab)
}

pub async fn reorder(w: &Worker, workspace_id: String, tab_ids: Vec<i64>) {
    if let Err(e) = with_db(w, move |db| {
        db.update_terminal_tab_sort_order(&workspace_id, &tab_ids)
            .map_err(|e| e.to_string())
    })
    .await
    {
        w.emitter.toast(
            super::ToastKind::Error,
            format!("Could not save terminal order: {e}"),
        );
    }
}

pub async fn delete_tab(w: &Worker, workspace_id: String, tab_id: i64) {
    let result = with_db(w, move |db| {
        db.delete_terminal_tab(&workspace_id, tab_id)
            .map_err(|e| e.to_string())
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(target: "claudette::terminal", tab_id, "delete terminal tab: {e}");
    }
}

pub fn new_tab_row(id: i64, workspace_id: &str, existing: &[TerminalTab]) -> TerminalTab {
    let mut n = 1;
    while existing.iter().any(|t| t.title == format!("Terminal {n}")) {
        n += 1;
    }
    TerminalTab {
        id,
        workspace_id: workspace_id.to_string(),
        title: format!("Terminal {n}"),
        kind: TerminalTabKind::Pty,
        is_script_output: false,
        sort_order: existing.len() as i32,
        created_at: chrono::Utc::now().to_rfc3339(),
        agent_chat_session_id: None,
        agent_tool_use_id: None,
        agent_task_id: None,
        output_path: None,
        task_status: None,
        task_summary: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_take_the_lowest_free_number() {
        let a = new_tab_row(1, "w", &[]);
        assert_eq!(a.title, "Terminal 1");
        let mut b = new_tab_row(2, "w", std::slice::from_ref(&a));
        assert_eq!(b.title, "Terminal 2");
        b.title = "Terminal 3".into();
        let c = new_tab_row(3, "w", &[a, b]);
        assert_eq!(c.title, "Terminal 2");
        assert_eq!(c.sort_order, 2);
    }

    #[test]
    fn rows_round_trip_through_sqlite() {
        let tmp = tempfile::tempdir().unwrap();
        let db = claudette::db::Database::open(&tmp.path().join("t.db")).unwrap();
        // terminal_tabs references workspaces; insert a minimal repo + ws.
        let repo = claudette::model::Repository {
            id: "r".into(),
            path: "/tmp".into(),
            name: "r".into(),
            path_slug: "r".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        let ws = claudette::model::Workspace {
            id: "w".into(),
            repository_id: "r".into(),
            name: "w".into(),
            branch_name: "main".into(),
            worktree_path: Some("/tmp".into()),
            status: claudette::model::WorkspaceStatus::Active,
            agent_status: claudette::model::AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        };
        db.insert_workspace(&ws).unwrap();
        let tab = new_tab_row(db.max_terminal_tab_id().unwrap() + 1, "w", &[]);
        db.insert_terminal_tab(&tab).unwrap();
        let rows = db.list_terminal_tabs_by_workspace("w").unwrap();
        assert!(
            rows.iter()
                .any(|r| r.id == tab.id && r.title == "Terminal 1")
        );
        let transcript = ensure_transcript(&db, "w", "cs1").unwrap();
        let second = ensure_transcript(&db, "w", "cs2").unwrap();
        assert_eq!(transcript.id, second.id);
        assert_eq!(second.agent_chat_session_id.as_deref(), Some("cs2"));
        assert_eq!(second.kind, TerminalTabKind::AgentTask);
        assert_eq!(db.list_terminal_tabs_by_workspace("w").unwrap().len(), 2);
        db.update_agent_shell_terminal_tab_status("cs2", Some("job-7"), "running", Some("build"))
            .unwrap();
        let active = ensure_transcript(&db, "w", "cs1").unwrap();
        assert_eq!(active.agent_task_id.as_deref(), Some("job-7"));
        assert_eq!(active.agent_chat_session_id.as_deref(), Some("cs2"));
        db.update_agent_shell_terminal_tab_status("cs2", Some("job-7"), "completed", Some("done"))
            .unwrap();
        let reopened = ensure_transcript(&db, "w", "cs2").unwrap();
        assert_eq!(reopened.task_status.as_deref(), Some("completed"));
        assert_eq!(reopened.task_summary.as_deref(), Some("done"));
        db.delete_terminal_tab("w", tab.id).unwrap();
        assert!(
            !db.list_terminal_tabs_by_workspace("w")
                .unwrap()
                .iter()
                .any(|r| r.id == tab.id)
        );
    }
}
