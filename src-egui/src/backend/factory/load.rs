//! Read models for the factory views, built straight from
//! `claudette::factory` on a fresh connection: the repository portfolio,
//! one factory's snapshot, one task's drawer data, and the workspace →
//! factory membership map the sidebar and the frame route on.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Local, Utc};
use claudette::db::Database;
use claudette::factory::insights::{self, FactoryInsights, FactoryOverviewRow, UsageTotals};
use claudette::factory::review_rounds::{self, ReviewRoundDetail};
use claudette::factory::stall::StallInputs;
use claudette::factory::{overview, proposal, recipe, state, status};
use claudette::model::factory_overview::{FactoryOverview, TaskStory};
use claudette::model::factory_proposal::{FactoryProposal, ProposalStatus};
use claudette::model::{
    Factory, FactoryRun, FactoryStatus, FactoryStatusSnapshot, FactoryTask, MembershipRole,
    RoleKind, RunStatus, TaskStage,
};

/// The start of today in local time, as UTC: what "today" means for
/// `done_today` and the portfolio's spend-today column.
pub fn local_midnight(now: DateTime<Utc>) -> DateTime<Utc> {
    let local = now.with_timezone(&Local);
    local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|t| t.and_local_timezone(Local).earliest())
        .map(|t| t.with_timezone(&Utc))
        .unwrap_or(now)
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// ------------------------------------------------------------ membership

/// What the sidebar and the workspace frame need to know about a workspace
/// that belongs to a factory.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub factory_id: String,
    pub factory_name: String,
    pub status: FactoryStatus,
    pub role: MembershipRole,
    pub lead_workspace_id: String,
    pub task_id: Option<String>,
    pub task_title: Option<String>,
    pub stage: Option<TaskStage>,
    /// Workers sort by stage, then the board's order (`compareChildren`).
    pub order: Option<(u8, i64, String)>,
    /// Leads count running or queued runs across the factory. A worker
    /// contributes one when its newest active task run is running.
    pub running: usize,
    /// Lead rows: tasks waiting on the owner's approval.
    pub awaiting: usize,
}

/// Workspace id → membership, for every factory whatever its status: an
/// archived factory still groups under its lead. Callers
/// that only care about live ones check `Member::status`.
pub fn memberships(db: &Database) -> Result<HashMap<String, Member>, String> {
    let mut out = HashMap::new();
    for f in db.list_factories().map_err(err)? {
        let tasks = db.list_factory_tasks(&f.id).map_err(err)?;
        let runs = db.list_factory_runs(&f.id).map_err(err)?;
        let running = runs
            .iter()
            .filter(|r| r.role_kind != RoleKind::Lead)
            .filter(|r| matches!(r.status, RunStatus::Running | RunStatus::Queued))
            .count();
        let awaiting = tasks
            .iter()
            .filter(|t| t.stage == TaskStage::AwaitingApproval)
            .count();
        // One pass over runs per factory, including when a task has several
        // reviewers. Queued and waiting runs can supersede a running one.
        let mut current: HashMap<&str, &FactoryRun> = HashMap::new();
        for r in &runs {
            if let Some(id) = r.task_id.as_deref()
                && matches!(
                    r.status,
                    RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
                )
                && current
                    .get(id)
                    .is_none_or(|prev| prev.created_at < r.created_at)
            {
                current.insert(id, r);
            }
        }
        let base = |role, task: Option<&FactoryTask>| Member {
            factory_id: f.id.clone(),
            factory_name: f.name.clone(),
            status: f.status,
            role,
            lead_workspace_id: f.lead_workspace_id.clone(),
            task_id: task.map(|t| t.id.clone()),
            task_title: task.map(|t| t.title.clone()),
            stage: task.map(|t| t.stage),
            order: task.map(|t| (t.stage as u8, t.sort_order, t.created_at.clone())),
            running: task.map_or(running, |t| {
                usize::from(
                    current
                        .get(t.id.as_str())
                        .is_some_and(|r| r.status == RunStatus::Running),
                )
            }),
            awaiting,
        };
        out.insert(
            f.lead_workspace_id.clone(),
            base(MembershipRole::Lead, None),
        );
        for t in &tasks {
            if let Some(ws) = &t.workspace_id
                && ws != &f.lead_workspace_id
            {
                out.insert(ws.clone(), base(MembershipRole::Worker, Some(t)));
            }
        }
        // Reviewer runs work in their own workspaces too.
        for r in &runs {
            let (Some(ws), Some(task_id)) = (&r.workspace_id, &r.task_id) else {
                continue;
            };
            if out.contains_key(ws) {
                continue;
            }
            let task = tasks.iter().find(|t| &t.id == task_id);
            out.insert(ws.clone(), base(MembershipRole::Worker, task));
        }
    }
    Ok(out)
}

/// The chat sessions of every review and merge-review run (`isReviewSession`).
pub fn review_sessions(db: &Database) -> Result<std::collections::HashSet<String>, String> {
    let mut out = std::collections::HashSet::new();
    for f in db.list_factories().map_err(err)? {
        let runs = db.list_factory_runs(&f.id).map_err(err)?;
        out.extend(
            runs.into_iter()
                .filter(|r| matches!(r.role_kind, RoleKind::Review | RoleKind::MergeReview))
                .filter_map(|r| r.chat_session_id),
        );
    }
    Ok(out)
}

// ------------------------------------------------------------- portfolio

/// A completed (or archived) factory: the portfolio lists it under
/// "Ended" rather than in the live table.
#[derive(Debug, Clone, PartialEq)]
pub struct EndedRow {
    pub factory_id: String,
    pub name: String,
    pub status: FactoryStatus,
    pub lead_workspace_id: String,
    pub done: usize,
    pub total: usize,
    pub updated_at: String,
}

/// Dashboard factories, optionally scoped to one project (`PortfolioPage`).
#[derive(Debug, Clone, PartialEq)]
pub struct Portfolio {
    pub repo_id: Option<String>,
    /// Active and paused factories (`get_factories_portfolio`).
    pub rows: Vec<FactoryOverviewRow>,
    /// Factory id → titles of tasks with a running or queued implement/fix run.
    pub working_on: HashMap<String, Vec<String>>,
    pub ended: Vec<EndedRow>,
    /// Open `propose_factory` cards from this repository's chats.
    pub proposals: Vec<FactoryProposal>,
}

pub fn portfolio(
    db: &Database,
    repo_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<Portfolio, String> {
    let inputs = StallInputs::from_settings(db).map_err(err)?;
    let all =
        insights::factories_portfolio_with(db, local_midnight(now), now, &inputs).map_err(err)?;
    let rows: Vec<FactoryOverviewRow> = all
        .rows
        .into_iter()
        .filter(|r| repo_id.is_none_or(|id| r.repository_id == id))
        .collect();
    let mut working_on = HashMap::new();
    for row in &rows {
        if row.workers_busy == 0 || row.status != FactoryStatus::Active {
            continue;
        }
        let tasks = db.list_factory_tasks(&row.factory_id).map_err(err)?;
        let mut titles: Vec<String> = Vec::new();
        for r in db.list_factory_runs(&row.factory_id).map_err(err)? {
            if !matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix)
                || !matches!(r.status, RunStatus::Running | RunStatus::Queued)
            {
                continue;
            }
            if let Some(t) = r
                .task_id
                .as_deref()
                .and_then(|id| tasks.iter().find(|t| t.id == id))
                && !titles.contains(&t.title)
            {
                titles.push(t.title.clone());
            }
        }
        working_on.insert(row.factory_id.clone(), titles);
    }
    // The dashboard needs just the live rows, never a history or a scan
    // through every project's chats for proposals.
    let mut result = Portfolio {
        repo_id: repo_id.map(str::to_owned),
        rows,
        working_on,
        ended: Vec::new(),
        proposals: Vec::new(),
    };
    let Some(repo_id) = repo_id else {
        return Ok(result);
    };
    let ended = &mut result.ended;
    for f in db.list_factories().map_err(err)? {
        if f.repository_id != repo_id
            || !matches!(f.status, FactoryStatus::Completed | FactoryStatus::Archived)
        {
            continue;
        }
        let tasks = db.list_factory_tasks(&f.id).map_err(err)?;
        ended.push(EndedRow {
            done: tasks.iter().filter(|t| t.stage == TaskStage::Done).count(),
            total: tasks.len(),
            factory_id: f.id,
            name: f.name,
            status: f.status,
            lead_workspace_id: f.lead_workspace_id,
            updated_at: f.updated_at,
        });
    }
    ended.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    result.proposals = open_proposals(db, repo_id)?;
    Ok(result)
}

/// Every open proposal raised in a chat of `repo_id`, newest first.
pub fn open_proposals(db: &Database, repo_id: &str) -> Result<Vec<FactoryProposal>, String> {
    let mut out = Vec::new();
    for ws in db.list_workspaces().map_err(err)? {
        if ws.repository_id != repo_id {
            continue;
        }
        for cs in db
            .list_chat_sessions_for_workspace(&ws.id, false)
            .map_err(err)?
        {
            out.extend(
                proposal::list(db, &cs.id)
                    .map_err(err)?
                    .into_iter()
                    .filter(|p| p.status == ProposalStatus::Open),
            );
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(out)
}

// -------------------------------------------------------------- snapshot

/// Everything the factory frame draws for one factory.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub factory: Factory,
    pub repo_name: String,
    pub overview: FactoryOverview,
    pub status: FactoryStatusSnapshot,
    pub insights: FactoryInsights,
    pub tasks: Vec<FactoryTask>,
    pub runs: Vec<FactoryRun>,
    /// Spend and tokens across every run plus the lead's unattributed turns.
    pub usage: UsageTotals,
    /// The same spend by role, model and task, with the token split.
    pub detail_usage: claudette::factory::usage::FactoryUsage,
    /// Task id → its review rounds, for tasks the loop engine has touched.
    pub rounds: BTreeMap<String, Vec<ReviewRoundDetail>>,
    /// Open proposals in the factory's repository.
    pub proposals: Vec<FactoryProposal>,
    /// Task id → commits and churn recorded in its worker workspace.
    pub churn: HashMap<String, Churn>,
}

/// Commits an agent made in a workspace (`agent_commits`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Churn {
    pub commits: i64,
    pub additions: i64,
    pub deletions: i64,
}

/// Read-only roll-up of `agent_commits` for the given workspaces, on its
/// own read-only connection (`Database` exposes no commit reader).
pub fn churn_by_workspace(
    db_path: &std::path::Path,
    workspaces: &[&str],
) -> Result<HashMap<String, Churn>, String> {
    let mut out = HashMap::new();
    if workspaces.is_empty() {
        return Ok(out);
    }
    let conn = rusqlite::Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(err)?;
    let mut stmt = conn
        .prepare(
            "SELECT COUNT(*), COALESCE(SUM(additions), 0), COALESCE(SUM(deletions), 0)
             FROM agent_commits WHERE workspace_id = ?1",
        )
        .map_err(err)?;
    for ws in workspaces {
        let c = stmt
            .query_row([ws], |r| {
                Ok(Churn {
                    commits: r.get(0)?,
                    additions: r.get(1)?,
                    deletions: r.get(2)?,
                })
            })
            .map_err(err)?;
        if c.commits > 0 {
            out.insert((*ws).to_string(), c);
        }
    }
    Ok(out)
}

impl Snapshot {
    pub fn task(&self, id: &str) -> Option<&FactoryTask> {
        self.tasks.iter().find(|t| t.id == id)
    }

    pub fn run(&self, id: &str) -> Option<&FactoryRun> {
        self.runs.iter().find(|r| r.id == id)
    }
}

/// `db_path` (the same database) is read once more, read-only, for churn.
pub fn snapshot(
    db: &Database,
    db_path: &std::path::Path,
    factory_id: &str,
    now: DateTime<Utc>,
) -> Result<Snapshot, String> {
    let factory = state::get_factory(db, factory_id).map_err(err)?;
    let inputs = StallInputs::from_settings(db).map_err(err)?;
    let overview =
        overview::factory_overview_with(db, factory_id, local_midnight(now), now, &inputs)
            .map_err(err)?;
    let status = status::factory_status_with(db, factory_id, now, &inputs).map_err(err)?;
    let insights = insights::factory_insights(db, factory_id).map_err(err)?;
    let tasks = state::list_tasks(db, factory_id).map_err(err)?;
    let runs = db.list_factory_runs(factory_id).map_err(err)?;
    let mut usage = insights.lead_without_run.clone();
    for r in &insights.by_run {
        usage.turns += r.totals.turns;
        usage.cost += r.totals.cost;
        usage.estimated_cost += r.totals.estimated_cost;
        usage.unpriced_turns += r.totals.unpriced_turns;
        usage.tokens += r.totals.tokens;
    }
    let mut rounds = BTreeMap::new();
    let touched = status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .filter(|t| t.review_round.is_some() || t.review_loop_state.is_some());
    for t in touched {
        let detail = review_rounds::task_review_rounds(db, factory_id, &t.id).map_err(err)?;
        if !detail.is_empty() {
            rounds.insert(t.id.clone(), detail);
        }
    }
    let repo_name = db
        .get_repository(&factory.repository_id)
        .map_err(err)?
        .map(|r| r.name)
        .unwrap_or_default();
    let proposals = open_proposals(db, &factory.repository_id)?;
    let ws: Vec<&str> = tasks
        .iter()
        .filter_map(|t| t.workspace_id.as_deref())
        .collect();
    let by_ws = churn_by_workspace(db_path, &ws)?;
    let churn = tasks
        .iter()
        .filter_map(|t| Some((t.id.clone(), *by_ws.get(t.workspace_id.as_deref()?)?)))
        .collect();
    Ok(Snapshot {
        factory,
        repo_name,
        overview,
        status,
        insights,
        tasks,
        runs,
        usage,
        detail_usage: claudette::factory::usage::factory_usage(db, factory_id).map_err(err)?,
        rounds,
        proposals,
        churn,
    })
}

// ------------------------------------------------------------ task drawer

#[derive(Debug, Clone, PartialEq)]
pub struct TaskDetail {
    pub task: FactoryTask,
    pub story: TaskStory,
    pub rounds: Vec<ReviewRoundDetail>,
    /// The task's runs, newest first.
    pub runs: Vec<FactoryRun>,
    /// The task's own events, for the run history's review rounds.
    pub events: Vec<claudette::model::FactoryEvent>,
    /// Branch of the attached worker workspace, when it still exists.
    pub branch: Option<String>,
    /// The review loop in force for the task, and whether it is its own.
    pub review_loop: Option<claudette::model::factory_review_loop::ReviewLoop>,
    pub loop_overridden: bool,
}

pub fn task_detail(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    now: DateTime<Utc>,
) -> Result<TaskDetail, String> {
    let task = state::get_task(db, task_id).map_err(err)?;
    if task.factory_id != factory_id {
        return Err(format!("task {task_id} is not in factory {factory_id}"));
    }
    let inputs = StallInputs::from_settings(db).map_err(err)?;
    let story = overview::task_story_with(db, task_id, now, &inputs).map_err(err)?;
    let rounds = review_rounds::task_review_rounds(db, factory_id, task_id).map_err(err)?;
    let mut runs: Vec<FactoryRun> = db
        .list_factory_runs(factory_id)
        .map_err(err)?
        .into_iter()
        .filter(|r| r.task_id.as_deref() == Some(task_id))
        .collect();
    runs.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    let branch = match &task.workspace_id {
        Some(ws) => db
            .list_workspaces()
            .map_err(err)?
            .into_iter()
            .find(|w| &w.id == ws)
            .map(|w| w.branch_name),
        None => None,
    };
    let factory = state::get_factory(db, factory_id).map_err(err)?;
    let in_force = review_rounds::task_loop(db, &factory.recipe, &task, None).map_err(err)?;
    Ok(TaskDetail {
        review_loop: in_force.review_loop,
        loop_overridden: in_force.overridden,
        task,
        story,
        rounds,
        runs,
        events: claudette::factory::journal::list_task_events_page(
            db, factory_id, task_id, None, 500,
        )
        .map_err(err)?,
        branch,
    })
}

/// `validate_recipe`, as display lines (errors first, then warnings).
pub fn recipe_issue_lines(r: &claudette::model::Recipe) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    for issue in recipe::validate_recipe(r) {
        let line = crate::views::factory::model::recipe_issue_text(&issue);
        if issue.is_warning() {
            warnings.push(line);
        } else {
            errors.push(line);
        }
    }
    (errors, warnings)
}
