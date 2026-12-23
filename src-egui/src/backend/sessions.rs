//! Session lists and user-initiated tab launches. These share the ordered
//! session queue with close, reorder and settings writes.
use super::{Event, ToastKind, Worker, with_db};
use claudette::db::Database;
use claudette::model::{ChatSession, PinnedPrompt, SessionStatus, WorkspaceStatus};

/// Travel with the create request and return with its exact database id.
/// Other sources (IPC, scheduling, SCM) can add tabs at any time.
#[derive(Debug, Clone)]
pub enum Launch {
    Model { id: String, provider: String },
    Pin(PinnedPrompt),
}

pub(super) fn list(
    db: &Database,
    ws: &str,
) -> Result<(Vec<ChatSession>, Vec<ChatSession>), String> {
    let active = db
        .list_chat_sessions_for_workspace(ws, false)
        .map_err(|e| e.to_string())?;
    let mut recent = Vec::new();
    // Avoid loading archived sessions on the usual path.
    if active.is_empty() {
        recent = db
            .list_chat_sessions_for_workspace(ws, true)
            .map_err(|e| e.to_string())?;
        recent.retain(|s| s.status == SessionStatus::Archived && s.turn_count > 0);
        recent.sort_by_cached_key(|s| {
            std::cmp::Reverse((
                crate::format::parse_timestamp(s.archived_at.as_deref().unwrap_or(&s.created_at)),
                crate::format::parse_timestamp(&s.created_at),
            ))
        });
        recent.truncate(5);
    }
    Ok((active, recent))
}

// Use only the redacted command_line event from the shared runner. Read
// back the winning value in case a different turn recorded it first.
fn save_invocation(db: &Database, cs: &str, line: &str) -> Result<Event, String> {
    db.set_chat_session_cli_invocation(cs, line)
        .map_err(|e| e.to_string())?;
    let row = db
        .get_chat_session(cs)
        .map_err(|e| e.to_string())?
        .ok_or("Chat session not found")?;
    Ok(Event::SessionInvocation {
        workspace_id: row.workspace_id,
        chat_session_id: row.id,
        line: row
            .cli_invocation
            .ok_or("Could not save the launch command")?,
    })
}

pub(super) async fn capture_invocation(w: &Worker, cs: &str, line: &str) -> bool {
    let (id, line) = (cs.to_owned(), line.to_owned());
    match with_db(w, move |db| save_invocation(db, &id, &line)).await {
        Ok(event) => {
            w.emitter.emit(event);
            true
        }
        Err(_) => {
            tracing::warn!(session=%cs,"Could not save the launch command");
            false
        }
    }
}

fn resolve(db: &Database, ws: &str, cs: &str) -> Result<ChatSession, String> {
    let row = db
        .get_chat_session(cs)
        .map_err(|e| e.to_string())?
        .filter(|s| s.workspace_id == ws)
        .ok_or("Chat session not found")?;
    if !db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .iter()
        .any(|w| w.id == ws && w.status == WorkspaceStatus::Active && w.worktree_path.is_some())
    {
        return Err("Restore the workspace before opening its chat.".into());
    }
    if row.status == SessionStatus::Archived {
        db.restore_chat_session(cs).map_err(|e| e.to_string())
    } else {
        Ok(row)
    }
}

pub(super) async fn open(w: &Worker, workspace_id: String, chat_session_id: String) {
    let (ws, cs) = (workspace_id.clone(), chat_session_id.clone());
    let result = with_db(w, move |db| resolve(db, &ws, &cs)).await;
    w.emitter.emit(Event::SessionOpened {
        workspace_id,
        chat_session_id,
        result,
    });
}

pub(super) async fn create(w: &Worker, workspace_id: String, launch: Option<Box<Launch>>) {
    let name = match launch.as_deref() {
        Some(Launch::Pin(pin)) => claudette::model::validate_session_name(&pin.display_name).ok(),
        _ => None,
    };
    let pin = match launch.as_deref() {
        Some(Launch::Pin(pin)) => Some(pin.display_name.clone()),
        _ => None,
    };
    let result = with_db(w, move |db| {
        let mut session = db
            .create_chat_session(&workspace_id)
            .map_err(|e| e.to_string())?;
        // A failed rename must never hide an already-created session.
        if let Some(name) = name
            && db.rename_chat_session(&session.id, &name).is_ok()
        {
            session.name = name;
            session.name_edited = true;
        }
        Ok(session)
    })
    .await;
    match result {
        Ok(session) => {
            let chat_session_id = session.id.clone();
            w.emitter.emit(Event::SessionCreated(session));
            if let Some(launch) = launch {
                w.emitter.emit(Event::ConfigureSession {
                    chat_session_id,
                    launch,
                });
            }
        }
        Err(e) => w.emitter.toast(
            ToastKind::Error,
            create_failure(pin.as_deref(), &e.to_string()),
        ),
    }
}

/// A pinned prompt that opens its own session names itself.
fn create_failure(pin: Option<&str>, error: &str) -> String {
    match pin {
        Some(name) => {
            tracing::warn!(target: "claudette::egui", error, "pinned prompt session failed");
            crate::i18n::tf("chat", "pinned_prompt_launch_failed", &[("name", &name)])
        }
        None => format!("Failed to create session: {error}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failed_pinned_launch_names_the_prompt() {
        assert!(super::create_failure(Some("Review"), "boom").contains("Review"));
        assert!(super::create_failure(None, "boom").contains("boom"));
    }

    use super::*;
    use crate::state::tests_support::{repository, workspace};

    #[test]
    fn invocation_belongs_to_the_originating_session_and_survives_respawns() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("sessions.db")).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let first = db.create_chat_session("w").unwrap();
        let other = db.create_chat_session("w").unwrap();
        let mut state = crate::state::AppState::default();
        state
            .sessions
            .insert("w".into(), vec![first.clone(), other.clone()]);
        state.active_session.insert("w".into(), other.id);
        let original = "claude --settings <redacted> <prompt>";
        let launch = save_invocation(&db, &first.id, original).unwrap();
        let respawn = save_invocation(&db, &first.id, "claude --resume x").unwrap();
        state.apply_event(respawn);
        state.apply_event(launch);
        assert_eq!(
            state.sessions["w"][0].cli_invocation.as_deref(),
            Some(original)
        );
        assert!(state.sessions["w"][1].cli_invocation.is_none());
        assert_eq!(
            db.get_chat_session(&first.id)
                .unwrap()
                .unwrap()
                .cli_invocation
                .as_deref(),
            Some(original)
        );
        assert!(save_invocation(&db, "deleted", "claude").is_err());
    }

    #[test]
    fn empty_tab_history_excludes_blank_and_foreign_chats_and_reopens_in_place() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("sessions.db")).unwrap();
        db.insert_repository(&repository("r")).unwrap();
        for id in ["w", "other"] {
            db.insert_workspace(&workspace(id)).unwrap();
            for row in db.list_chat_sessions_for_workspace(id, false).unwrap() {
                db.archive_chat_session_only(&row.id).unwrap();
            }
        }
        for id in ["w", "other"] {
            for i in 0..7 {
                let cs = db.create_chat_session(id).unwrap().id;
                db.save_chat_session_state(&cs, "agent-id", i).unwrap();
                db.archive_chat_session_only(&cs).unwrap();
            }
        }
        let (active, recent) = list(&db, "w").unwrap();
        assert!(active.is_empty());
        assert_eq!(recent.len(), 5);
        assert!(
            recent
                .iter()
                .all(|s| s.turn_count > 0 && s.workspace_id == "w")
        );
        let cs = &recent[0];
        assert!(resolve(&db, "other", &cs.id).is_err());
        assert!(resolve(&db, "w", "gone").is_err());
        assert_eq!(
            db.get_chat_session(&cs.id).unwrap().unwrap().status,
            SessionStatus::Archived
        );
        for _ in 0..2 {
            let restored = resolve(&db, "w", &cs.id).unwrap();
            assert_eq!(restored.turn_count, cs.turn_count);
            assert_eq!(restored.session_id.as_deref(), Some("agent-id"));
            assert!(restored.archived_at.is_none());
            assert_eq!(restored.status, SessionStatus::Active);
        }
        let (active, recent) = list(&db, "w").unwrap();
        assert!(recent.is_empty());
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, cs.id);
    }
}
