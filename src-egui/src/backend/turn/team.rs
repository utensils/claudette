//! Claude Code agent teams: a named teammate gets its own chat tab, which
//! does the work. Launches through
//! `CLAUDE_CODE_TEAMMATE_COMMAND` arrive in `os::teammate` instead.

use serde::Deserialize;

use super::{Event, SendExtras, TurnOptions, Worker, with_db};
use crate::backend::scheduler::SchedUpdate;
use claudette::db::Database;

/// Redirect unless switched off (Settings, "teammates in tabs").
pub(super) fn enabled(db: &Database) -> bool {
    let value = db.get_app_setting("team_agent_session_tabs_enabled");
    value.ok().flatten().as_deref() != Some("false")
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Input {
    team_name: Option<String>,
    name: Option<String>,
    prompt: Option<String>,
    description: Option<String>,
    model: Option<String>,
    plan_mode_required: Option<bool>,
}

#[derive(Debug, PartialEq)]
struct Teammate {
    tab: String,
    prompt: String,
    model: Option<String>,
    plan: bool,
}

/// `None` for a plain subagent.
fn teammate(input: &str) -> Option<Teammate> {
    let input: Input = serde_json::from_str(input).ok()?;
    let text = |s: Option<String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
    let (team, name) = (text(input.team_name)?, text(input.name)?);
    let mut prompt = format!(
        "You are Claude Code teammate `{name}` in team `{team}`. This teammate was redirected into a Claudette session tab. Report progress and final results here.\n\n{}",
        text(input.prompt)?
    );
    if let Some(task) = text(input.description) {
        prompt = format!("Task: {task}\n\n{prompt}");
    }
    Some(Teammate {
        tab: format!("{team} / {name}"),
        prompt,
        model: input.model,
        plan: input.plan_mode_required.unwrap_or(false),
    })
}

/// An `Agent` call has its whole input: open a tab if it names a teammate.
pub(super) fn launched(w: &Worker, parent: &str, tool: &str, input: &str) {
    let Some(mate) = teammate(input) else {
        return;
    };
    let (w, parent, tool) = (w.clone(), parent.to_owned(), tool.to_owned());
    crate::backend::spawn_detached(async move {
        if let Err(error) = open(&w, parent, tool, mate).await {
            tracing::warn!(target: "claudette::egui", %error, "could not open a teammate's tab");
        }
    });
}

async fn open(w: &Worker, parent: String, tool: String, mate: Teammate) -> Result<(), String> {
    let model = mate.model.clone();
    let made = with_db(w, move |db| {
        if !enabled(db) {
            return Ok(None);
        }
        // Claims the launch, so a replayed call opens nothing.
        let Some((session, runs)) = db
            .create_team_agent_tab(&parent, &tool)
            .map_err(|e| e.to_string())?
        else {
            return Ok(None);
        };
        let (backends, gates) = crate::backend::chat_ops::read_backends(db);
        let get = |k: &str| db.get_app_setting(k).ok().flatten();
        let (backend_id, model) = crate::backend::scheduler_runner::request_defaults(
            &backends,
            gates,
            get("default_agent_backend").as_deref(),
            get("default_model").as_deref(),
            None,
            model.as_deref(),
        )?;
        Ok(Some((session, runs, backend_id, model)))
    })
    .await?;
    let Some((session, runs, backend_id, model)) = made else {
        return Ok(());
    };
    let (ws, cs) = (session.workspace_id.clone(), session.id.clone());
    // Added without leaving the lead's tab.
    let added = SchedUpdate::SessionAdded(Box::new(session));
    w.emitter.emit(Event::Scheduler(Box::new(added)));
    for run in runs {
        w.emitter.emit(Event::SubagentRun(run));
    }
    if let Err(error) = crate::backend::data::rename_session(w, cs.clone(), &mate.tab).await {
        tracing::warn!(target: "claudette::egui", %error, "could not name a teammate's tab");
    }
    let options = TurnOptions {
        model,
        backend_id,
        plan_mode: mate.plan,
        permission_level: "full".into(),
        effort: None,
        thinking: false,
        fast: false,
        chrome: false,
        disable_1m_context: false,
    };
    let extras = SendExtras {
        from_agent: true,
        ..SendExtras::default()
    };
    super::send_message_with(w, ws, cs, mate.prompt, options, Vec::new(), extras).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_named_teammate_gets_a_tab() {
        let mate = teammate(
            r#"{"description":"Read files","team_name":"readers","name":"one",
                "model":"haiku","plan_mode_required":true,"prompt":"Read src/main.rs"}"#,
        )
        .unwrap();
        assert_eq!(mate.tab, "readers / one");
        assert_eq!(mate.model.as_deref(), Some("haiku"));
        assert!(mate.plan);
        assert!(mate.prompt.starts_with("Task: Read files\n\nYou are"));
        assert!(mate.prompt.contains("teammate `one` in team `readers`"));
        assert!(mate.prompt.ends_with("Read src/main.rs"));
        for plain in [
            r#"{"description":"plain","prompt":"do work"}"#,
            r#"{"team_name":"t","name":"n","prompt":"  "}"#,
            "{",
        ] {
            assert_eq!(teammate(plain), None);
        }
    }

    #[tokio::test]
    async fn switched_off_it_opens_nothing() {
        let (_dir, w, db) = super::super::tests::worker();
        let lead = db.create_chat_session("w").unwrap().id;
        assert!(enabled(&db));
        let before = db.list_chat_sessions_for_workspace("w", true).unwrap();
        db.set_app_setting("team_agent_session_tabs_enabled", "false")
            .unwrap();
        let mate = teammate(r#"{"team_name":"t","name":"n","prompt":"go"}"#).unwrap();
        open(&w, lead, "tool".into(), mate).await.unwrap();
        let tabs = db.list_chat_sessions_for_workspace("w", true).unwrap();
        assert_eq!(tabs.len(), before.len());
    }
}
