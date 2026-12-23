//! The agent session row around a turn (reopened when one starts, closed
//! with a reason when its process goes away), commit capture for the
//! metrics, and recovery from an expired sign-in.

use claudette::db::Database;
use claudette::model::EndReason;

use super::{TurnContext, Worker, notes, with_db};
use crate::backend::settings::agents::auth::looks_like_auth_failure;

/// How the agent's side of a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    /// A `result`, with the limit it failed on, if any.
    Result(Option<EndReason>),
    /// A `result` that failed because the agent is signed out.
    SignedOut,
    /// The process went away. `ready`: it had reported `init`.
    Exited { code: Option<i32>, ready: bool },
}

/// A turn is starting. A stop, a limit or a crash closed the row of a
/// session that now goes on.
pub(super) async fn begin(w: &Worker, sid: &str, turns: u32) {
    let sid = sid.to_owned();
    let saved = with_db(w, move |db| {
        reopen(db, &sid, turns).map_err(|e| e.to_string())
    })
    .await;
    if let Err(error) = saved {
        tracing::warn!(target: "claudette::egui", %error, "failed to reopen the agent session");
    }
}

fn reopen(db: &Database, sid: &str, turns: u32) -> rusqlite::Result<()> {
    if db.get_app_setting("first_session_at")?.is_none() {
        db.set_app_setting("first_session_at", &chrono::Utc::now().to_rfc3339())?;
    }
    db.reopen_agent_session(sid)?;
    db.update_agent_session_turn(sid, turns)
}

/// Forget the runtime's resume id: the process never confirmed it, or its
/// sign-in expired. A chat with earlier turns keeps them through a fresh id
/// at turn zero, which the next send seeds from the stored messages.
fn restart(db: &Database, chat: &str, history: bool) -> rusqlite::Result<()> {
    if !history {
        return db.clear_chat_session_state(chat);
    }
    db.save_chat_session_state(chat, &uuid::Uuid::new_v4().to_string(), 0)
}

fn close(db: &Database, chat: &str, sid: &str, history: bool, end: End) -> rusqlite::Result<()> {
    let (reason, forget) = match end {
        End::SignedOut => (Some(EndReason::Error), true),
        End::Result(limit) => (limit, false),
        End::Exited { ready: false, .. } => (Some(EndReason::Error), true),
        End::Exited { code, .. } => (Some(EndReason::from_process_exit(code)), false),
    };
    if let Some(reason) = reason
        && !sid.is_empty()
    {
        db.end_agent_session(sid, reason)?;
    }
    if forget {
        restart(db, chat, history)?;
    }
    Ok(())
}

/// The line of a crashed agent's stderr that says it is signed out.
fn sign_in_error(stderr: &[String]) -> Option<String> {
    stderr
        .iter()
        .map(|line| line.trim())
        .filter(|line| !claudette::agent::review_gate::is_review_notice(line))
        .find(|line| looks_like_auth_failure(line))
        .map(str::to_owned)
}

/// Runs after the turn's own state was saved and before the UI hears that
/// it finished, so the metrics it then reloads are current.
pub(super) async fn settle(
    w: &Worker,
    ctx: &TurnContext,
    chat: &str,
    sid: &str,
    history: bool,
    end: End,
    stderr: &[String],
) {
    if end == End::SignedOut {
        // The process holds the expired credentials.
        let ids = w.runtime.close(chat).await;
        crate::backend::mcp_bridge::resolved(w, chat, ids);
    }
    let (cs, id) = (chat.to_owned(), sid.to_owned());
    let closed = with_db(w, move |db| {
        close(db, &cs, &id, history, end).map_err(|e| e.to_string())
    })
    .await;
    if let Err(error) = closed {
        tracing::warn!(target: "claudette::egui", %error, "failed to close the agent session");
    }
    if let End::Exited { code, .. } = end
        && code != Some(0)
        && let Some(line) = sign_in_error(stderr)
    {
        notes::post(w, &ctx.workspace_id, chat, line).await;
    }
    claudette::metrics::capture_session_commits(
        &w.db_path,
        &ctx.workspace_id,
        sid,
        &ctx.repo_id,
        &ctx.worktree,
    )
    .await;
}

/// Close the row as stopped. Written before the interrupt, because the
/// process exit it causes would otherwise be recorded as a crash.
pub(super) async fn stopped(w: &Worker, sid: &str) {
    let sid = sid.to_owned();
    let _ = with_db(w, move |db| {
        db.end_agent_session(&sid, EndReason::Stopped)
            .map_err(|e| e.to_string())
    })
    .await;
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
        db.insert_agent_session("sid", "w", "r").unwrap();
        db.save_chat_session_state(&cs, "sid", 3).unwrap();
        (db, cs)
    }

    fn reason(db: &Database) -> Option<String> {
        db.get_agent_session_end("sid").unwrap().unwrap().2
    }

    fn saved(db: &Database, cs: &str) -> (Option<String>, u32) {
        let s = db.get_chat_session(cs).unwrap().unwrap();
        (s.session_id, s.turn_count)
    }

    #[test]
    fn limits_and_crashes_close_the_row_and_the_next_turn_reopens_it() {
        let (db, cs) = fixture();
        close(&db, &cs, "sid", true, End::Result(None)).unwrap();
        assert_eq!(reason(&db), None, "an answered turn keeps the session open");
        for (end, want) in [
            (End::Result(Some(EndReason::Limit)), "limit"),
            (
                End::Exited {
                    code: Some(1),
                    ready: true,
                },
                "error",
            ),
            (
                End::Exited {
                    code: Some(0),
                    ready: true,
                },
                "completed",
            ),
        ] {
            close(&db, &cs, "sid", true, end).unwrap();
            assert_eq!(reason(&db).as_deref(), Some(want));
            assert_eq!(saved(&db, &cs), (Some("sid".into()), 3), "still resumable");
            reopen(&db, "sid", 4).unwrap();
            assert_eq!(reason(&db), None);
        }
        assert!(db.get_app_setting("first_session_at").unwrap().is_some());
    }

    #[test]
    fn an_unconfirmed_or_signed_out_session_is_not_resumed() {
        let died = End::Exited {
            code: Some(1),
            ready: false,
        };
        let (db, cs) = fixture();
        close(&db, &cs, "sid", false, died).unwrap();
        assert_eq!(saved(&db, &cs), (None, 0));

        for end in [died, End::SignedOut] {
            let (db, cs) = fixture();
            close(&db, &cs, "sid", true, end).unwrap();
            assert_eq!(reason(&db).as_deref(), Some("error"));
            let (sid, turns) = saved(&db, &cs);
            assert_eq!(turns, 0);
            assert!(sid.is_some_and(|s| s != "sid"), "earlier turns are kept");
        }
    }

    #[test]
    fn a_stop_is_not_recorded_as_a_crash() {
        let (db, cs) = fixture();
        db.end_agent_session("sid", EndReason::Stopped).unwrap();
        let exit = End::Exited {
            code: None,
            ready: true,
        };
        close(&db, &cs, "sid", true, exit).unwrap();
        assert_eq!(reason(&db).as_deref(), Some("stopped"));
    }

    #[test]
    fn finds_the_sign_in_line() {
        let lines = ["warming up".to_owned(), "  API Error: 401 nope ".to_owned()];
        assert_eq!(
            sign_in_error(&lines).as_deref(),
            Some("API Error: 401 nope")
        );
        assert_eq!(sign_in_error(&lines[..1]), None);
    }
}
