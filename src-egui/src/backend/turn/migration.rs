//! A resume id belongs to the runtime which issued it. A picker change can
//! be reverted, queued or rejected, so move history only at the next send.
use claudette::agent::history_seeder::build_migration_prelude;
use claudette::agent_backend::AgentBackendRuntimeHarness as Harness;
use claudette::db::Database;
use claudette::model::{ChatRole, ChatSession, EndReason};

use super::rt;

/// Claude only honors --chrome on a fresh launch. A resume keeps the
/// original session's access, even after a process restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Owner {
    harness: Harness,
    chrome: bool,
}

impl Owner {
    pub(super) fn new(harness: Harness, chrome: bool) -> Self {
        Self {
            harness,
            chrome: chrome && harness == Harness::ClaudeCode,
        }
    }
}

fn owner_key(chat: &str) -> String {
    format!("session_runtime:{chat}")
}

fn remember(db: &Database, chat: &str, sid: &str, owner: Option<Owner>) -> rusqlite::Result<()> {
    let value = serde_json::json!([sid, owner]).to_string();
    db.set_app_setting(&owner_key(chat), &value)
}

/// Older clients have no ownership marker. Prefer the last recorded turn
/// over mutable provider preferences. A removed provider is ambiguous, so
/// start fresh with history rather than passing its id to another runtime.
fn owner(db: &Database, chat: &str, sid: &str) -> rusqlite::Result<Option<Owner>> {
    if let Some(value) = db.get_app_setting(&owner_key(chat))?
        && let Ok((saved, harness)) = serde_json::from_str::<(String, Option<Owner>)>(&value)
        && saved == sid
    {
        return Ok(harness);
    }
    let chrome = db
        .get_app_setting(&format!("chrome_enabled:{chat}"))?
        .or(db.get_app_setting("default_chrome")?)
        .as_deref()
        == Some("true");
    if let Some(id) = db.last_chat_message_id_for_session(chat)?
        && let Some(row) = db.get_turn_usage(&id)?
        && let Some(value) = row.harness
    {
        return Ok(serde_json::from_value(serde_json::Value::String(value))
            .ok()
            .map(|h| Owner::new(h, chrome)));
    }
    let (backends, _) = crate::backend::chat_ops::read_backends(db);
    let model = db.get_app_setting(&format!("model:{chat}"))?;
    let provider = db
        .get_app_setting(&format!("model_provider:{chat}"))?
        .or(db.get_app_setting("default_agent_backend")?);
    Ok(
        rt::select_backend(&backends, provider.as_deref(), model.as_deref(), None)
            .ok()
            .map(|b| Owner::new(b.effective_harness(), chrome)),
    )
}

/// A model and its provider are saved separately. Retain the old owner
/// before either setting is overwritten, including for pre-usage sessions.
pub(in crate::backend) fn save_setting(
    db: &Database,
    key: &str,
    value: &str,
) -> rusqlite::Result<()> {
    set_setting(db, key, Some(value))
}

/// [`save_setting`], where `None` removes the setting.
pub(in crate::backend) fn set_setting(
    db: &Database,
    key: &str,
    value: Option<&str>,
) -> rusqlite::Result<()> {
    let write = |db: &Database| match value {
        Some(value) => db.set_app_setting(key, value),
        None => db.delete_app_setting(key),
    };
    let Some(chat) = key
        .strip_prefix("model:")
        .or_else(|| key.strip_prefix("model_provider:"))
        .or_else(|| key.strip_prefix("chrome_enabled:"))
    else {
        return write(db);
    };
    db.in_transaction(|db| {
        if let Some(session) = db.get_chat_session(chat)?
            && let Some(sid) = session
                .session_id
                .as_deref()
                .filter(|s| !s.is_empty() && session.turn_count > 0)
        {
            remember(db, chat, sid, owner(db, chat, sid)?)?;
        }
        write(db)
    })
}

fn changing(db: &Database, chat: &ChatSession, next: Owner) -> rusqlite::Result<bool> {
    let Some(sid) = chat
        .session_id
        .as_deref()
        .filter(|s| !s.trim().is_empty() && chat.turn_count > 0)
    else {
        // New chats, resets and continuations after rollback or fork.
        return Ok(false);
    };
    Ok(owner(db, &chat.id, sid)? != Some(next))
}

fn history(db: &Database, chat: &str) -> rusqlite::Result<Option<String>> {
    let mut messages = db.list_chat_messages_for_session(chat)?;
    messages.retain(|m| m.role != ChatRole::System);
    Ok(build_migration_prelude(&messages))
}

pub(super) async fn register(
    w: &super::Worker,
    ctx: &super::TurnContext,
    chat: &str,
    sid: &str,
    owner: Owner,
) -> Option<String> {
    let (chat, sid, ws, repo, turns) = (
        chat.to_owned(),
        sid.to_owned(),
        ctx.workspace_id.clone(),
        ctx.repo_id.clone(),
        ctx.turn_count,
    );
    match super::with_db(w, move |db| {
        bind(db, &chat, &sid, turns, owner, &ws, &repo).map_err(|e| e.to_string())?;
        Ok(sid)
    })
    .await
    {
        Ok(id) => Some(id),
        Err(error) => {
            tracing::warn!(target:"claudette::egui", %error,"failed to register the agent launch");
            None
        }
    }
}

/// Keep the ownership marker and resume id together, including when the
/// runtime reports a canonical thread id different from its launch UUID.
pub(super) fn bind(
    db: &Database,
    chat: &str,
    sid: &str,
    turns: u32,
    harness: Owner,
    ws: &str,
    repo: &str,
) -> rusqlite::Result<()> {
    db.in_transaction(|db| {
        let prior = db.get_chat_session(chat)?.and_then(|s| s.session_id);
        if let Some(old) = prior.as_deref().filter(|s| !s.is_empty() && *s != sid) {
            db.end_agent_session(old, EndReason::Stopped)?;
        }
        db.save_chat_session_state(chat, sid, turns)?;
        remember(db, chat, sid, Some(harness))?;
        db.insert_agent_session(sid, ws, repo)?;
        db.reopen_agent_session(sid)?;
        db.update_agent_session_turn(sid, turns)
    })
}

/// Called only after provider validation and the running-job guard. A
/// rejected send or a cancelled picker must not consume the old transcript.
pub(super) async fn prepare(
    w: &super::Worker,
    ctx: &mut super::TurnContext,
    chat: &str,
    next: Owner,
    compact: bool,
) -> Result<Option<String>, String> {
    if ctx.turn_count == 0 || ctx.saved_session_id.is_none() {
        return Ok(None);
    }
    let id = chat.to_string();
    let expected = ctx.saved_session_id.clone();
    let migrated = super::with_db(w, move |db| {
        let saved = db
            .get_chat_session(&id)
            .map_err(|e| e.to_string())?
            .ok_or("Chat no longer exists")?;
        if saved.session_id != expected {
            return Err("Chat changed during launch. Please retry.".to_string());
        }
        if !changing(db, &saved, next).map_err(|e| e.to_string())? {
            return Ok(None);
        }
        if compact {
            return Err(
                "Send a message to transfer the conversation to Codex before compacting it.".into(),
            );
        }
        history(db, &id).map(Some).map_err(|e| e.to_string())
    })
    .await?;
    if let Some(prelude) = migrated {
        ctx.saved_session_id = None;
        ctx.turn_count = 0;
        // Suppress the first-message naming heuristic in an existing chat.
        ctx.name_edited = true;
        return Ok(prelude);
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};

    fn fixture() -> (Database, String) {
        let db = Database::open_in_memory().unwrap();
        db.insert_repository(&repository("r")).unwrap();
        db.insert_workspace(&workspace("w")).unwrap();
        let cs = db.create_chat_session("w").unwrap().id;
        (db, cs)
    }

    #[test]
    fn legacy_model_changes_keep_the_owner_until_a_new_runtime_actually_starts() {
        let (db, cs) = fixture();
        let changed = |h| {
            changing(
                &db,
                &db.get_chat_session(&cs).unwrap().unwrap(),
                Owner::new(h, false),
            )
            .unwrap()
        };
        assert!(!changed(Harness::CodexAppServer));
        db.save_chat_session_state(&cs, "original", 3).unwrap();
        db.insert_agent_session("original", "w", "r").unwrap();
        let provider = format!("model_provider:{cs}");
        db.set_app_setting(&provider, "anthropic").unwrap();
        for (key, value) in [(format!("model:{cs}"), "gpt-6-luna"), (provider, "codex")] {
            save_setting(&db, &key, value).unwrap();
        }
        assert!(changed(Harness::CodexAppServer));
        assert!(!changed(Harness::ClaudeCode));
        bind(
            &db,
            &cs,
            "provisional",
            0,
            Owner::new(Harness::CodexAppServer, false),
            "w",
            "r",
        )
        .unwrap();
        bind(
            &db,
            &cs,
            "thread-123",
            1,
            Owner::new(Harness::CodexAppServer, false),
            "w",
            "r",
        )
        .unwrap();
        assert!(changed(Harness::ClaudeCode));
        assert!(!changed(Harness::CodexAppServer));
        for sid in ["original", "provisional"] {
            assert!(db.get_agent_session_end(sid).unwrap().unwrap().0.is_some());
        }
        assert!(
            db.get_agent_session_end("thread-123")
                .unwrap()
                .unwrap()
                .0
                .is_none()
        );
        db.clear_chat_session_state(&cs).unwrap();
        assert!(!changed(Harness::ClaudeCode));
    }

    #[test]
    fn chrome_toggle_requires_a_fresh_claude_session_even_after_a_restart() {
        let (db, cs) = fixture();
        let key = format!("chrome_enabled:{cs}");
        let owner = |enabled| Owner::new(Harness::ClaudeCode, enabled);
        db.save_chat_session_state(&cs, "legacy", 1).unwrap();
        let changed = |enabled| {
            changing(
                &db,
                &db.get_chat_session(&cs).unwrap().unwrap(),
                owner(enabled),
            )
            .unwrap()
        };
        save_setting(&db, &key, "true").unwrap();
        assert!(changed(true));
        save_setting(&db, &key, "false").unwrap();
        assert!(!changed(false));
        bind(&db, &cs, "browser", 1, owner(true), "w", "r").unwrap();
        assert!(changed(false));
        assert!(!changed(true));
        assert_eq!(
            Owner::new(Harness::Acp, true),
            Owner::new(Harness::Acp, false)
        );
    }

    #[test]
    fn legacy_unknown_provider_migrates_without_pulling_another_tab_or_system_message() {
        use claudette::chat::{BuildAssistantArgs, build_assistant_chat_message};
        let (db, cs) = fixture();
        db.save_chat_session_state(&cs, "previous", 2).unwrap();
        db.set_app_setting(&format!("model_provider:{cs}"), "removed")
            .unwrap();
        assert!(
            changing(
                &db,
                &db.get_chat_session(&cs).unwrap().unwrap(),
                Owner::new(Harness::ClaudeCode, false)
            )
            .unwrap()
        );
        let other = db.create_chat_session("w").unwrap();
        for (chat_session_id, role, text) in [
            (&cs, ChatRole::User, "first-user"),
            (&cs, ChatRole::System, "system-marker"),
            (&other.id, ChatRole::Assistant, "foreign-marker"),
            (&cs, ChatRole::Assistant, "reply-marker"),
        ] {
            let mut m = build_assistant_chat_message(BuildAssistantArgs {
                workspace_id: "w",
                chat_session_id,
                content: text.into(),
                thinking: None,
                usage: None,
                created_at: "2026-12-20 06:12:00".into(),
            });
            m.role = role;
            db.insert_chat_message(&m).unwrap();
        }
        let prelude = history(&db, &cs).unwrap().unwrap();
        assert!(prelude.find("first-user").unwrap() < prelude.find("reply-marker").unwrap());
        assert!(!prelude.contains("foreign-marker"));
        assert!(!prelude.contains("system-marker"));
        assert_eq!(db.count_chat_messages_for_session(&cs).unwrap(), 3);
    }
}
