//! Factory verbs for the opt-in debug driver (`debug_server.rs`), kept in
//! their own module so the driver stays under the god-file line:
//!
//! - `factory_state`: memberships, the open factory / tab / drawer, loaded
//!   snapshots and portfolios.
//! - `open_portfolio {repo_id?}`: waits for the portfolio to load.
//! - `open_factory {factory_id, tab?}`: selects the lead workspace on `tab`
//!   (`overview`, `board`, `tracks`, `review_loop`, `proposals`, `recipe`,
//!   `report`, `chat`) and waits for its snapshot.
//! - `factory_tab {tab}`, `open_task {task_id}`, `close_drawer`,
//!   `open_factory_setup {repo_id?}`.
//! - `seed_factories {repo_path}` (debug builds only): writes
//!   `claudette::factory::dev_seed` into the database, then re-hydrates.

use std::path::Path;

use serde_json::{Value, json};

use crate::backend::Command;
use crate::backend::factory::FactoryCmd;
use crate::factory_state::{FactoryAction, FactoryTab};
use crate::state::{Action, AppState, View};

/// A factory read the driver waits for.
#[derive(Debug, Clone)]
pub enum FactoryWait {
    Snapshot(String),
    Portfolio(String),
    Task(String),
}

impl FactoryWait {
    /// `Some` once loaded (or failed), after at least two painted frames.
    pub fn poll(&self, s: &AppState, frames: u64) -> Option<Result<Value, String>> {
        if frames < 2 {
            return None;
        }
        match self {
            Self::Snapshot(id) => {
                let l = s.factory.snapshots.get(id)?;
                if l.loading {
                    return None;
                }
                match (&l.data, &l.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(d), None) => Some(Ok(snapshot_json(d))),
                    _ => None,
                }
            }
            Self::Portfolio(repo) => {
                let l = s.factory.portfolios.get(repo)?;
                if l.loading {
                    return None;
                }
                match (&l.data, &l.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(p), None) => Some(Ok(json!({
                        "repo_id": repo,
                        "rows": p.rows.iter().map(|r| json!({
                            "factory_id": r.factory_id, "name": r.name,
                            "status": r.status.as_str(), "needs_you": r.needs_you,
                            "done": r.done, "total": r.total,
                            "workers_busy": r.workers_busy,
                        })).collect::<Vec<_>>(),
                        "ended": p.ended.len(),
                        "proposals": p.proposals.len(),
                    }))),
                    _ => None,
                }
            }
            Self::Task(task) => {
                let d = s.factory.drawer.as_ref()?;
                if &d.task_id != task || d.detail.loading {
                    return None;
                }
                match (&d.detail.data, &d.detail.error) {
                    (_, Some(e)) => Some(Err(e.clone())),
                    (Some(t), None) => Some(Ok(json!({
                        "task_id": t.task.id, "title": t.task.title,
                        "stage": t.task.stage.as_str(),
                        "story_entries": t.story.entries.len(),
                        "rounds": t.rounds.len(), "runs": t.runs.len(),
                    }))),
                    _ => None,
                }
            }
        }
    }
}

/// What a factory verb asks the driver to do.
pub enum Out {
    Reply(Value),
    /// Reply after the change has been painted.
    Frames,
    Wait(FactoryWait),
}

fn snapshot_json(d: &crate::backend::factory::Snapshot) -> Value {
    let cols = crate::views::factory::model::board_columns(&d.status);
    json!({
        "factory_id": d.factory.id,
        "name": d.factory.name,
        "status": d.factory.status.as_str(),
        "health": crate::views::factory::model::health_sentence(Some(&d.overview.health)),
        "columns": cols.iter().map(|c| json!({
            "stage": c.stage.as_str(), "title": c.title, "total": c.total,
            "workers": c.workers,
        })).collect::<Vec<_>>(),
        "needs_you": d.overview.needs_you.len(),
        "lanes_busy": d.overview.lanes_busy,
        "tasks": d.tasks.len(),
        "runs": d.runs.len(),
        "rounds": d.rounds.len(),
        "proposals": d.proposals.len(),
        "spent_usd": d.usage.cost,
    })
}

pub fn state_json(s: &AppState) -> Value {
    let current = s
        .selected_workspace
        .as_deref()
        .and_then(|w| s.factory.member(w));
    json!({
        "members": s.factory.members.len(),
        "factories": s.factory.members.values()
            .filter(|m| m.role == claudette::model::MembershipRole::Lead)
            .map(|m| json!({"factory_id": m.factory_id, "name": m.factory_name,
                            "lead_workspace_id": m.lead_workspace_id,
                            "status": m.status.as_str()}))
            .collect::<Vec<_>>(),
        "portfolio_repo": s.factory.portfolio_repo,
        "current_factory": current.map(|m| m.factory_id.clone()),
        "current_role": current.map(|m| format!("{:?}", m.role).to_lowercase()),
        "tab": current.map(|m| s.factory.tab(&m.factory_id).id()),
        "drawer_task": s.factory.drawer.as_ref().map(|d| d.task_id.clone()),
        "setup_open": s.factory.setup.is_some(),
        "setup_step": s.factory.setup.as_ref().map(|x| x.step),
        "snapshots_loaded": s.factory.snapshots.values().filter(|l| l.data.is_some()).count(),
    })
}

fn param(p: &Value, key: &str) -> Option<String> {
    p.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Handle a factory verb; `None` when `cmd` is not one.
pub fn dispatch(
    cmd: &str,
    p: &Value,
    s: &mut AppState,
    db_path: &Path,
) -> Option<Result<Out, String>> {
    Some(match cmd {
        "factory_state" => Ok(Out::Reply(state_json(s))),
        "open_portfolio" => {
            let repo = param(p, "repo_id")
                .or_else(|| {
                    s.factory.members.values().find_map(|m| {
                        s.workspace(&m.lead_workspace_id)
                            .map(|w| w.repository_id.clone())
                    })
                })
                .or_else(|| s.repos.first().map(|r| r.id.clone()));
            match repo {
                Some(repo) => {
                    s.act(Action::Factory(FactoryAction::OpenPortfolio(repo.clone())));
                    Ok(Out::Wait(FactoryWait::Portfolio(repo)))
                }
                None => Err("no repository".into()),
            }
        }
        "open_factory" => {
            let id = param(p, "factory_id").or_else(|| {
                s.factory
                    .members
                    .values()
                    .find(|m| m.role == claudette::model::MembershipRole::Lead)
                    .map(|m| m.factory_id.clone())
            });
            let Some(id) = id else {
                return Some(Err("no factory".into()));
            };
            let tab = match param(p, "tab") {
                Some(t) => match FactoryTab::parse(&t) {
                    Some(t) => t,
                    None => return Some(Err(format!("unknown tab {t:?}"))),
                },
                None => FactoryTab::Overview,
            };
            let lead = s
                .factory
                .members
                .values()
                .find(|m| m.factory_id == id && m.role == claudette::model::MembershipRole::Lead)
                .map(|m| m.lead_workspace_id.clone());
            match lead {
                Some(lead_workspace_id) => {
                    s.act(Action::Factory(FactoryAction::OpenFactory {
                        factory_id: id.clone(),
                        lead_workspace_id,
                        tab,
                    }));
                    Ok(Out::Wait(FactoryWait::Snapshot(id)))
                }
                None => Err(format!("unknown factory {id}")),
            }
        }
        "factory_tab" => {
            let current = s
                .selected_workspace
                .as_deref()
                .and_then(|w| s.factory.member(w))
                .map(|m| m.factory_id.clone());
            let tab = param(p, "tab").and_then(|t| FactoryTab::parse(&t));
            match (current, tab) {
                (Some(factory_id), Some(tab)) => {
                    s.act(Action::Factory(FactoryAction::SetTab { factory_id, tab }));
                    Ok(Out::Frames)
                }
                (None, _) => Err("no factory workspace selected".into()),
                (_, None) => Err("missing or unknown tab".into()),
            }
        }
        "open_task" => {
            let Some(task_id) = param(p, "task_id") else {
                return Some(Err("missing task_id".into()));
            };
            let factory_id = s
                .factory
                .snapshots
                .iter()
                .find(|(_, l)| l.data.as_ref().is_some_and(|d| d.task(&task_id).is_some()))
                .map(|(id, _)| id.clone());
            match factory_id {
                Some(factory_id) => {
                    s.act(Action::Factory(FactoryAction::OpenTask {
                        factory_id,
                        task_id: task_id.clone(),
                    }));
                    Ok(Out::Wait(FactoryWait::Task(task_id)))
                }
                None => Err(format!("task {task_id} is not in a loaded factory")),
            }
        }
        "close_drawer" => {
            s.factory.drawer = None;
            Ok(Out::Frames)
        }
        "open_factory_setup" => {
            s.act(Action::Factory(FactoryAction::ShowSetup(param(
                p, "repo_id",
            ))));
            Ok(Out::Frames)
        }
        "seed_factories" => seed(p, s, db_path),
        _ => return None,
    })
}

#[cfg(debug_assertions)]
fn seed(p: &Value, s: &mut AppState, db_path: &Path) -> Result<Out, String> {
    let repo_path = param(p, "repo_path").ok_or("missing repo_path")?;
    let db = claudette::db::Database::open(db_path).map_err(|e| e.to_string())?;
    let seeded = claudette::factory::dev_seed::seed(&db, &repo_path)?;
    s.send(Command::Hydrate);
    s.send(Command::Factory(FactoryCmd::LoadMemberships));
    if s.view == View::Portfolio {
        s.view = View::Dashboard;
    }
    Ok(Out::Reply(json!({
        "repository_id": seeded.repository_id,
        "active": seeded.active.id,
        "completed": seeded.completed.id,
        "archived": seeded.archived.id,
    })))
}

#[cfg(not(debug_assertions))]
fn seed(_: &Value, _: &mut AppState, _: &Path) -> Result<Out, String> {
    let _ = (
        Command::Hydrate,
        FactoryCmd::LoadMemberships,
        View::Dashboard,
    );
    Err("seed_factories is only available in debug builds".into())
}
