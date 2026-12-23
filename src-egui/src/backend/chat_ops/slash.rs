//! I/O for local composer commands. Keep usage counts and plan file
//! reads off the UI thread. Only the explicit Clear action erases history.
use crate::backend::{Event, Worker, blocking, rollback, with_db};
use crate::i18n::tf;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub enum Job {
    Record { workspace: String, name: String },
    Plan { session: String, path: String },
    Clear(rollback::ClearRequest),
    Schedule(Box<crate::backend::scheduler::Submit>),
    ResetFactoryRefusal(String),
}

#[derive(Debug, Clone)]
pub enum Outcome {
    Advertised {
        workspace: String,
        session: String,
        provider: Option<String>,
        source: &'static str,
        commands: Vec<claudette::agent::AcpSlashCommand>,
    },
    Usage {
        workspace: String,
        counts: HashMap<String, i64>,
    },
    Message {
        session: String,
        text: String,
    },
    Cleared(rollback::ClearRequest),
    Scheduled(String),
}

pub async fn run(w: &Worker, job: Job) {
    let result = match job {
        Job::Record { workspace, name } => {
            let ws = workspace.clone();
            let result = with_db(w, move |db| {
                db.record_slash_command_usage(&ws, &name)
                    .map_err(|e| e.to_string())?;
                db.get_slash_command_usage(&ws).map_err(|e| e.to_string())
            })
            .await;
            let Ok(counts) = result else { return };
            Outcome::Usage { workspace, counts }
        }
        Job::Plan { session, path } => {
            let (chat, file) = (session.clone(), path.clone());
            let result = blocking(move || crate::chat_state::plan_file::load(&chat, &file)).await;
            let text = match result {
                Ok(Ok(plan)) => format!(
                    "{}\n\n{plan}",
                    tf("chat", "slash_plan_file_header", &[("path", &path)])
                ),
                _ => tf(
                    "chat",
                    "slash_failed",
                    &[
                        ("command", &"/plan open"),
                        ("error", &"Cannot read this plan file."),
                    ],
                ),
            };
            Outcome::Message { session, text }
        }
        Job::ResetFactoryRefusal(session) => {
            let _ = with_db(w, move |db| {
                crate::backend::factory::live::proposals::clear_factory_proposal_refusal_in(
                    db, &session,
                )
                .map_err(|e| e.to_string())
            })
            .await;
            return;
        }
        Job::Schedule(submit) => {
            use claudette::scheduling::{ScheduleTarget, ScheduledTaskKind};
            let ScheduleTarget::Session(session) = submit.target.clone() else {
                return;
            };
            let command = if submit.kind == ScheduledTaskKind::Cron {
                "/loop"
            } else {
                "/schedule"
            };
            match with_db(w, move |db| {
                crate::backend::scheduler::save(db, None, &submit)
            })
            .await
            {
                Ok(_) => {
                    crate::backend::scheduler_runner::wake();
                    Outcome::Scheduled(session)
                }
                Err(error) => Outcome::Message {
                    session,
                    text: tf(
                        "chat",
                        "slash_failed",
                        &[("command", &command), ("error", &error)],
                    ),
                },
            }
        }
        Job::Clear(req) => match rollback::clear_conversation(w, &req).await {
            Ok(()) => Outcome::Cleared(req),
            Err(error) => Outcome::Message {
                session: req.session,
                text: tf(
                    "chat",
                    "slash_failed",
                    &[("command", &"/clear"), ("error", &error)],
                ),
            },
        },
    };
    w.emitter.emit(Event::SlashResult(result));
}
