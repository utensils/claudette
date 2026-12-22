//! `claudette factory …` — drive factories (a lead agent working a backlog
//! through worker and reviewer agents) in the running app.
//!
//! Each command turns into one `factory_*` IPC call (see
//! `src-tauri/src/commands/factory/ipc.rs`), after resolving `<factory>`
//! (an id or an unambiguous name) with `factory_list` and `--repo` with
//! `list_repositories`. `list`, `show`, `run list`, `events` and
//! `owner-action list` print a table unless `--json` is set; every other
//! command prints the JSON the app returned.
//!
//! Errors: the app answers with `{code, message}`. The CLI prints the
//! message (exit 1) and, with `--json`, also the object on stdout.

mod render;

use std::error::Error;
use std::path::PathBuf;

use clap::Subcommand;
use serde_json::{Value, json};

use crate::commands::chat::resolve_prompt;
use crate::ipc::CallError;
use crate::{discovery, ipc, output};

#[derive(Subcommand, Debug)]
pub enum Action {
    /// List factories. Pair with `--json` for scripting.
    List,
    /// Print a factory's stored row (settings, recipe, status) as JSON.
    Get {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// Show a factory's status: its board, active runs, open owner
    /// actions, recent decisions and spend. `--json` prints the raw
    /// status snapshot.
    Show {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// Create a factory: a lead workspace whose agent works the backlog.
    Create {
        /// Repository id or unambiguous name (`claudette repo list`).
        #[arg(long)]
        repo: String,
        /// Factory name.
        #[arg(long)]
        name: String,
        /// What the factory should achieve. `@file` reads it from a file,
        /// `-` from stdin.
        #[arg(long)]
        goal: String,
        /// A recipe as a JSON file. Omit to use the repository's or the
        /// app's recipe.
        #[arg(long)]
        recipe_file: Option<PathBuf>,
        /// Most worker runs at once (default: the recipe's, else 3).
        #[arg(long)]
        max_workers: Option<i64>,
        /// Spend limit in USD: a finite number, zero or more.
        #[arg(long, value_parser = parse_budget)]
        budget: Option<f64>,
        /// An initial backlog task title. Repeat for more, in order.
        #[arg(long = "task", conflicts_with = "tasks_file")]
        tasks: Vec<String>,
        /// Initial backlog tasks as a JSON array file (objects with `title`
        /// and optional `spec`, `acceptance`, `out_of_scope`, `risk`,
        /// `depends_on_index`, `hot_files`).
        #[arg(long, conflicts_with = "tasks")]
        tasks_file: Option<PathBuf>,
        /// Create it paused as a draft: no brief is sent and nothing runs
        /// until `claudette factory resume` starts it.
        #[arg(long)]
        draft: bool,
        /// Grant a standing permission. Repeat for more. All are off
        /// unless granted.
        #[arg(long = "permission", value_parser = PERMISSIONS)]
        permissions: Vec<String>,
        /// Delivery mode: `per-task-pr` (default, one PR per task) or
        /// `integration-branch` (tasks land on one shared branch for a single PR).
        #[arg(long, value_parser = DELIVERY_MODES)]
        delivery: Option<String>,
        /// Custom integration branch name (requires or implies `--delivery integration-branch`).
        #[arg(long)]
        integration_branch: Option<String>,
        /// Accept an open agent factory proposal (`claudette factory proposal list`).
        #[arg(long)]
        proposal: Option<String>,
        /// Chat session whose context is included in the lead's first brief.
        #[arg(long)]
        source_chat: Option<String>,
        /// Validate the setup without creating a factory; prints any issues as JSON.
        #[arg(long)]
        validate: bool,
    },
    /// Link a factory to its single pull request (for integration-branch delivery).
    Link {
        /// Factory id or unambiguous name.
        factory: String,
        /// Pull request number.
        #[arg(long)]
        pr: Option<i64>,
        /// Pull request URL.
        #[arg(long)]
        pr_url: Option<String>,
    },
    /// Pause a factory: no new runs and no lead wakes until resumed.
    Pause {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// Resume a paused factory and wake its lead. A draft's first resume
    /// starts it: its lead gets the brief.
    Resume {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// Complete a factory. Refused while a worker or reviewer runs.
    Complete {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// Archive a factory. Refused while a worker or reviewer runs.
    Archive {
        /// Factory id or unambiguous name.
        factory: String,
        /// Also archive the worker workspaces (their branches are kept).
        #[arg(long)]
        archive_workers: bool,
    },
    /// Change a factory's settings. Only the given flags change.
    Settings {
        /// Factory id or unambiguous name.
        factory: String,
        /// New name.
        #[arg(long)]
        name: Option<String>,
        /// New goal. `@file` reads it from a file, `-` from stdin.
        #[arg(long)]
        goal: Option<String>,
        /// Most worker runs at once.
        #[arg(long)]
        max_workers: Option<i64>,
        /// Spend limit in USD: a finite number, zero or more.
        #[arg(long, value_parser = parse_budget, conflicts_with = "clear_budget")]
        budget: Option<f64>,
        /// Remove the spend limit.
        #[arg(long)]
        clear_budget: bool,
        /// Replace the recipe with this JSON file.
        #[arg(long)]
        recipe_file: Option<PathBuf>,
        /// Replace the factory's standing permissions with these (repeat for more).
        #[arg(long = "permission", value_parser = PERMISSIONS, conflicts_with = "clear_permissions")]
        permissions: Vec<String>,
        /// Revoke all standing permissions.
        #[arg(long, conflicts_with = "permissions")]
        clear_permissions: bool,
    },
    /// Backlog tasks.
    Task {
        #[command(subcommand)]
        action: TaskAction,
    },
    /// The backlog's order.
    Backlog {
        #[command(subcommand)]
        action: BacklogAction,
    },
    /// Worker runs.
    Run {
        #[command(subcommand)]
        action: RunAction,
    },
    /// Reviewer runs.
    Review {
        #[command(subcommand)]
        action: ReviewAction,
    },
    /// The recipe roles a run can be spawned for (the lead excluded).
    Roles {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// The decision log.
    Decision {
        #[command(subcommand)]
        action: DecisionAction,
    },
    /// Things the factory needs the owner to do.
    #[command(name = "owner-action")]
    OwnerActions {
        #[command(subcommand)]
        action: OwnerActionAction,
    },
    /// Lessons the factory learned.
    Lesson {
        #[command(subcommand)]
        action: LessonAction,
    },
    /// The factory's event log, oldest first. Without `--after`, the
    /// newest `--limit` events.
    Events {
        /// Factory id or unambiguous name.
        factory: String,
        /// Only events with an id greater than this.
        #[arg(long)]
        after: Option<i64>,
        /// How many events (default 200, at most 500).
        #[arg(long)]
        limit: Option<i64>,
    },
    /// Spend and tokens, by role and by task.
    Usage {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// The factory's dashboard data as JSON: spend per run and per hour,
    /// and the timeline the Tracks view draws.
    Insights {
        /// Factory id or unambiguous name.
        factory: String,
    },
    /// One line per active or paused factory as JSON: agents running, tasks
    /// awaiting approval, open owner actions and spend today.
    Overview {
        /// Count spend since this RFC 3339 time (default: today's local
        /// midnight on the app's machine).
        #[arg(long)]
        since: Option<String>,
        /// Print one sentence per factory (its health and what needs you)
        /// and the inbox total instead of JSON. `--json` wins.
        #[arg(long)]
        text: bool,
    },
    /// Estimate a factory's cost and wall-clock time from this repository's history.
    Estimate {
        /// Repository id or unambiguous name (`claudette repo list`).
        #[arg(long)]
        repo: String,
        /// Number of tasks in the plan.
        #[arg(long)]
        tasks: usize,
        /// How many of those tasks are risky.
        #[arg(long, default_value_t = 0)]
        risky: usize,
        /// Parallel worker limit.
        #[arg(long, default_value_t = 3)]
        max_workers: i64,
    },
    /// All-factories portfolio rows and inbox counts as JSON.
    Portfolio {
        /// Count spend since this RFC 3339 time (default: today's local
        /// midnight on the app's machine).
        #[arg(long)]
        since: Option<String>,
    },
    /// Agent factory proposals (`propose_factory`).
    Proposal {
        #[command(subcommand)]
        action: ProposalAction,
    },
    /// Parse a natural-language review loop description into a loop config (saves nothing).
    #[command(name = "describe-review-loop")]
    DescribeReviewLoop {
        /// Plain-English description of the review loop.
        text: String,
        /// Repository id or unambiguous name for role catalog lookup.
        #[arg(long)]
        repo: Option<String>,
    },
    /// A task's review loop: its rounds (the default), or your answer when
    /// the loop stopped to ask, or the task's own loop. Answers and loop
    /// changes are owner only.
    #[command(name = "review-loop")]
    #[command(group(clap::ArgGroup::new("loop_action").args(
        ["run_round", "accept", "take_over", "loop_file", "clear_loop"]
    )))]
    ReviewLoop {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Run one more review round (one yes buys exactly one round).
        #[arg(long)]
        run_round: bool,
        /// Accept the change with its findings open; they become deferred.
        #[arg(long)]
        accept: bool,
        /// Stop the loop and block the task: you take it over.
        #[arg(long)]
        take_over: bool,
        /// Give the task its own loop, from a JSON file holding the
        /// `review.loop` shorthand (it wins over the recipe's).
        #[arg(long)]
        loop_file: Option<PathBuf>,
        /// Drop the task's own loop; the recipe's applies again.
        #[arg(long)]
        clear_loop: bool,
    },
}

/// Fields of a task, shared by `task add` and `task update`.
#[derive(clap::Args, Debug, Default)]
pub struct TaskFields {
    /// The task's spec. `@file` reads it from a file, `-` from stdin.
    #[arg(long)]
    spec: Option<String>,
    /// An acceptance bullet. Repeat for more.
    #[arg(long = "acceptance")]
    acceptance: Vec<String>,
    /// What is out of scope.
    #[arg(long)]
    out_of_scope: Option<String>,
    /// `routine` or `risky`.
    #[arg(long)]
    risk: Option<String>,
    /// Id of a task that must be done first. Repeat for more.
    #[arg(long = "depends-on")]
    depends_on: Vec<String>,
    /// A repo-relative path the task expects to edit. Repeat for more.
    #[arg(long = "hot-file")]
    hot_files: Vec<String>,
}

#[derive(Subcommand, Debug)]
pub enum TaskAction {
    /// Add a task to the end of the backlog.
    Add {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task title.
        title: String,
        #[command(flatten)]
        fields: TaskFields,
    },
    /// Edit a task. Each given flag replaces that field; a repeatable flag
    /// replaces the whole list.
    Update {
        /// Task id.
        task: String,
        /// New title.
        #[arg(long)]
        title: Option<String>,
        #[command(flatten)]
        fields: TaskFields,
        /// Empty the acceptance list.
        #[arg(long, conflicts_with = "acceptance")]
        clear_acceptance: bool,
        /// Empty the dependency list.
        #[arg(long, conflicts_with = "depends_on")]
        clear_depends_on: bool,
        /// Empty the hot-file list.
        #[arg(long, conflicts_with = "hot_files")]
        clear_hot_files: bool,
    },
    /// Move a task to another board stage: `backlog`, `in_flight`,
    /// `in_review`, `awaiting_approval` or `done`.
    Move {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Target stage.
        stage: String,
        /// Why, for the event log.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Mark a task blocked.
    Block {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Why it is blocked.
        reason: String,
    },
    /// Clear a task's block.
    Unblock {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
    },
    /// Start a task over from the base branch. Its workspace is detached
    /// and kept with its branch (one still active is archived), and the
    /// task returns to the backlog; the next implement run gets a fresh
    /// workspace. Refused while a run on the task is unsettled or its
    /// review round is open, and for a task that is done.
    Restart {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Why the earlier work is abandoned; shown on the task.
        #[arg(long)]
        reason: String,
    },
    /// Ask for changes to a task awaiting your approval. Closes its open
    /// approval request and wakes the lead with the note. Owner only.
    #[command(name = "request-changes")]
    RequestChanges {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// What should change. `@file` reads it from a file, `-` from stdin.
        #[arg(long)]
        note: String,
    },
    /// Link a task to an issue and/or a pull request. Only the given
    /// fields change.
    Link {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Issue number.
        #[arg(long)]
        issue: Option<i64>,
        /// Issue URL.
        #[arg(long)]
        issue_url: Option<String>,
        /// Pull request number.
        #[arg(long)]
        pr: Option<i64>,
        /// Pull request URL.
        #[arg(long)]
        pr_url: Option<String>,
    },
    /// Print a task's story (runs, reviews, events, decisions) as JSON.
    Story {
        /// Task id.
        task: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum ProposalAction {
    /// List proposals created in a chat session.
    List {
        /// Chat session id.
        chat_session_id: String,
    },
    /// Print one factory proposal as JSON.
    Get {
        /// Proposal id.
        proposal: String,
    },
    /// Dismiss an open proposal ("keep working here"). Owner only.
    Dismiss {
        /// Proposal id.
        proposal: String,
    },
    /// Allow the agent to propose a factory again in a chat after a dismissal. Owner only.
    #[command(name = "clear-refusal")]
    ClearRefusal {
        /// Chat session id.
        chat_session_id: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum BacklogAction {
    /// Set the backlog's order. Name every backlog task, first to last.
    Reorder {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task ids, in the new order.
        #[arg(required = true)]
        tasks: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum RunAction {
    /// Start a worker run for a task with a recipe role
    /// (`claudette factory roles`).
    Spawn {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Recipe role id, e.g. `implement-routine`.
        role: String,
        /// Why this role, for the run record.
        #[arg(long)]
        reason: Option<String>,
        /// A risk the worker should check. Repeat for more.
        #[arg(long = "risk")]
        risks: Vec<String>,
        /// Something already decided. Repeat for more.
        #[arg(long = "decided")]
        decided: Vec<String>,
    },
    /// Start a fix round on a settled worker run.
    Resume {
        /// The worker run to fix.
        run: String,
        /// A note for the worker.
        #[arg(long)]
        note: Option<String>,
        /// Blocking findings to fix, as a JSON array file.
        #[arg(long)]
        findings_file: Option<PathBuf>,
    },
    /// Stop a run and its agent. The lead's run ends only with its factory.
    Stop {
        /// Run id.
        run: String,
        /// Why, for the run record.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Steer a short check-in into a silent run's running turn: at most
    /// once per silence, and only into a persistent Claude Code or Codex session.
    Nudge {
        /// Run id.
        run: String,
    },
    /// Print a run's validated report.
    Report {
        /// Factory id or unambiguous name.
        factory: String,
        /// Run id.
        run: String,
    },
    /// List the factory's runs, oldest first.
    List {
        /// Factory id or unambiguous name.
        factory: String,
        /// Only this task's runs.
        #[arg(long)]
        task: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum ReviewAction {
    /// Start a review of a task's work in its workspace.
    Spawn {
        /// Factory id or unambiguous name.
        factory: String,
        /// Task id.
        task: String,
        /// Review role id (default: the recipe's first review role).
        #[arg(long)]
        role: Option<String>,
        /// A risk the reviewer should check. Repeat for more.
        #[arg(long = "risk")]
        risks: Vec<String>,
        /// Something already decided. Repeat for more.
        #[arg(long = "decided")]
        decided: Vec<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum DecisionAction {
    /// Record a decision; it gets the next D-number.
    Add {
        /// Factory id or unambiguous name.
        factory: String,
        /// The decision.
        text: String,
        /// Why.
        #[arg(long)]
        reason: Option<String>,
        /// The task this decision is about (a task id of this factory); it
        /// then shows on that task.
        #[arg(long)]
        task: Option<String>,
    },
}

#[derive(Subcommand, Debug)]
pub enum OwnerActionAction {
    /// Ask the owner to do something.
    Add {
        /// Factory id or unambiguous name.
        factory: String,
        /// What the owner should do.
        text: String,
    },
    /// Mark an owner action done.
    Done {
        /// Factory id or unambiguous name.
        factory: String,
        /// The action's event id (`owner-action list`).
        action: i64,
        /// A note for the lead.
        #[arg(long)]
        note: Option<String>,
    },
    /// List open owner actions, newest first.
    List {
        /// Factory id or unambiguous name.
        factory: String,
    },
}

#[derive(Subcommand, Debug)]
pub enum LessonAction {
    /// Record a lesson.
    Add {
        /// Factory id or unambiguous name.
        factory: String,
        /// The lesson.
        text: String,
    },
}

/// How a command's result is printed without `--json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Render {
    Json,
    List,
    Show,
    Runs,
    Events,
    OwnerActions,
    Overview,
    Proposals,
}

/// One IPC call, before `<factory>` and `--repo` are resolved to ids.
#[derive(Debug)]
struct Request {
    method: &'static str,
    params: Value,
    /// A `<factory>` argument to resolve into `params.factory_id`.
    factory: Option<String>,
    /// A `--repo` argument to resolve into `params.repository_id`.
    repo: Option<String>,
    render: Render,
    /// Methods the running app must list in `capabilities` before this
    /// call is sent: an older app would silently drop a field the call
    /// relies on. Each pair is `(ipc_method, user_facing_feature)`.
    requires: Vec<(&'static str, &'static str)>,
}

impl Request {
    fn new(method: &'static str, params: Value) -> Self {
        Self {
            method,
            params,
            factory: None,
            repo: None,
            render: Render::Json,
            requires: Vec::new(),
        }
    }
    fn of(mut self, factory: String) -> Self {
        self.factory = Some(factory);
        self
    }
    fn render(mut self, render: Render) -> Self {
        self.render = render;
        self
    }
    fn require(mut self, method: &'static str, feature: &'static str) -> Self {
        self.requires.push((method, feature));
        self
    }
}

fn read_json_file(path: &PathBuf) -> Result<Value, Box<dyn Error>> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(serde_json::from_str(&text).map_err(|e| format!("{} is not JSON: {e}", path.display()))?)
}

/// Set `params[key]` when `value` is `Some`.
fn put<T: serde::Serialize>(params: &mut Value, key: &str, value: Option<T>) {
    if let Some(v) = value {
        params[key] = json!(v);
    }
}

/// Set `params[key]` when `list` is not empty.
fn put_list(params: &mut Value, key: &str, list: Vec<String>) {
    if !list.is_empty() {
        params[key] = json!(list);
    }
}

fn task_fields(params: &mut Value, fields: TaskFields) -> Result<(), Box<dyn Error>> {
    put(
        params,
        "spec",
        fields.spec.as_deref().map(resolve_prompt).transpose()?,
    );
    put_list(params, "acceptance", fields.acceptance);
    put(params, "out_of_scope", fields.out_of_scope);
    put(params, "risk", fields.risk);
    put_list(params, "depends_on", fields.depends_on);
    put_list(params, "hot_files", fields.hot_files);
    Ok(())
}

/// The IPC call for an action. Reads `@file`/`-` text and JSON files;
/// resolves nothing over IPC.
fn request(action: Action) -> Result<Request, Box<dyn Error>> {
    let f = |method, factory: String| Request::new(method, json!({})).of(factory);
    Ok(match action {
        Action::List => Request::new("factory_list", json!({})).render(Render::List),
        Action::Get { factory } => f("factory_get", factory),
        Action::Show { factory } => f("factory_status", factory).render(Render::Show),
        Action::Create {
            repo,
            name,
            goal,
            recipe_file,
            max_workers,
            budget,
            tasks,
            tasks_file,
            draft,
            permissions,
            delivery,
            integration_branch,
            proposal,
            source_chat,
            validate,
        } => {
            let mut params = json!({ "name": name, "goal": resolve_prompt(&goal)? });
            put(
                &mut params,
                "recipe",
                recipe_file.as_ref().map(read_json_file).transpose()?,
            );
            put(&mut params, "max_workers", max_workers);
            put(&mut params, "budget_usd", budget);
            if let Some(path) = tasks_file.as_ref() {
                let value = read_json_file(path)?;
                if !value.is_array() {
                    return Err(
                        format!("{} must contain a JSON array of tasks", path.display()).into(),
                    );
                }
                params["tasks"] = value;
            } else if !tasks.is_empty() {
                params["tasks"] = tasks.iter().map(|t| json!({ "title": t })).collect();
            }
            if !permissions.is_empty() {
                params["permissions"] = permissions
                    .iter()
                    .map(|p| (p.clone(), json!(true)))
                    .collect();
            }
            let effective_delivery = match (delivery.as_deref(), integration_branch.is_some()) {
                (Some("per-task-pr"), true) => {
                    return Err(
                        "--integration-branch cannot be used with --delivery per-task-pr".into(),
                    );
                }
                (Some("per-task-pr"), false) => Some("per_task_pr"),
                (Some("integration-branch"), _) | (None, true) => Some("integration_branch"),
                (None, false) => None,
                (Some(other), _) => {
                    return Err(format!("unknown --delivery value {other:?}").into());
                }
            };
            put(&mut params, "delivery_mode", effective_delivery);
            put(&mut params, "integration_branch", integration_branch);
            put(&mut params, "proposal_id", proposal.as_deref());
            put(
                &mut params,
                "source_chat_session_id",
                source_chat.as_deref(),
            );
            let method = if validate {
                DRAFT_METHOD
            } else {
                "factory_create"
            };
            let mut r = Request::new(method, params);
            if validate {
                r = r.require(DRAFT_METHOD, "--validate");
            }
            if draft {
                // An app from before drafts ignores `start` and would
                // start the factory (and spend): check it knows drafts.
                // `--permission` needs no check: `permissions` predates it.
                r.params["start"] = json!(false);
                r = r.require(DRAFT_METHOD, "--draft");
            }
            if source_chat.is_some() {
                r = r.require(DRAFT_METHOD, "--source-chat");
            }
            if proposal.is_some() {
                r = r.require(PROPOSAL_METHOD, "--proposal");
            }
            if effective_delivery.is_some() {
                // An app from before integration-branch delivery ignores
                // `delivery_mode` / `integration_branch`: check it lists
                // `factory_link_pr` (which ships together with it).
                r = r.require(DELIVERY_MODE_METHOD, "--delivery / --integration-branch");
            }
            r.repo = Some(repo);
            r
        }
        Action::Link {
            factory,
            pr,
            pr_url,
        } => {
            let mut params = json!({});
            put(&mut params, "pr_number", pr);
            put(&mut params, "pr_url", pr_url);
            if params.as_object().is_some_and(|o| o.is_empty()) {
                return Err("nothing to link: pass --pr or --pr-url".into());
            }
            Request::new("factory_link_pr", params).of(factory)
        }
        Action::Pause { factory } => f("factory_pause", factory),
        Action::Resume { factory } => f("factory_resume", factory),
        Action::Complete { factory } => f("factory_complete", factory),
        Action::Archive {
            factory,
            archive_workers,
        } => Request::new(
            "factory_archive",
            json!({ "archive_workers": archive_workers }),
        )
        .of(factory),
        Action::Settings {
            factory,
            name,
            goal,
            max_workers,
            budget,
            clear_budget,
            recipe_file,
            permissions,
            clear_permissions,
        } => {
            let mut patch = json!({});
            put(&mut patch, "name", name);
            put(
                &mut patch,
                "goal",
                goal.as_deref().map(resolve_prompt).transpose()?,
            );
            put(&mut patch, "max_workers", max_workers);
            put(&mut patch, "budget_usd", budget);
            if clear_budget {
                patch["budget_usd"] = Value::Null;
            }
            put(
                &mut patch,
                "recipe",
                recipe_file.as_ref().map(read_json_file).transpose()?,
            );
            if clear_permissions {
                patch["permissions"] = json!({});
            } else if !permissions.is_empty() {
                patch["permissions"] = permissions
                    .iter()
                    .map(|p| (p.clone(), json!(true)))
                    .collect();
            }
            if patch.as_object().is_some_and(|o| o.is_empty()) {
                return Err("nothing to change: pass at least one setting flag".into());
            }
            Request::new("factory_update_settings", json!({ "patch": patch })).of(factory)
        }
        Action::Task { action } => match action {
            TaskAction::Add {
                factory,
                title,
                fields,
            } => {
                let mut params = json!({ "title": title });
                task_fields(&mut params, fields)?;
                Request::new("factory_task_create", params).of(factory)
            }
            TaskAction::Update {
                task,
                title,
                fields,
                clear_acceptance,
                clear_depends_on,
                clear_hot_files,
            } => {
                let mut patch = json!({});
                put(&mut patch, "title", title);
                task_fields(&mut patch, fields)?;
                for (clear, key) in [
                    (clear_acceptance, "acceptance"),
                    (clear_depends_on, "depends_on"),
                    (clear_hot_files, "hot_files"),
                ] {
                    if clear {
                        patch[key] = json!([]);
                    }
                }
                if patch.as_object().is_some_and(|o| o.is_empty()) {
                    return Err("nothing to change: pass at least one field flag".into());
                }
                Request::new(
                    "factory_task_update",
                    json!({ "task_id": task, "patch": patch }),
                )
            }
            TaskAction::Move {
                factory,
                task,
                stage,
                reason,
            } => {
                let mut params = json!({ "task_id": task, "to": stage });
                put(&mut params, "reason", reason);
                Request::new("factory_task_move", params).of(factory)
            }
            TaskAction::Block {
                factory,
                task,
                reason,
            } => Request::new(
                "factory_task_block",
                json!({ "task_id": task, "reason": reason }),
            )
            .of(factory),
            TaskAction::Restart {
                factory,
                task,
                reason,
            } => Request::new(
                "factory_task_restart",
                json!({ "task_id": task, "reason": reason }),
            )
            .of(factory),
            TaskAction::RequestChanges {
                factory,
                task,
                note,
            } => Request::new(
                "factory_task_request_changes",
                json!({ "task_id": task, "note": resolve_prompt(&note)? }),
            )
            .of(factory),
            TaskAction::Unblock { factory, task } => {
                Request::new("factory_task_block", json!({ "task_id": task })).of(factory)
            }
            TaskAction::Link {
                factory,
                task,
                issue,
                issue_url,
                pr,
                pr_url,
            } => {
                let mut params = json!({ "task_id": task });
                put(&mut params, "issue_number", issue);
                put(&mut params, "issue_url", issue_url);
                put(&mut params, "pr_number", pr);
                put(&mut params, "pr_url", pr_url);
                if params.as_object().is_some_and(|o| o.len() == 1) {
                    return Err(
                        "nothing to link: pass --issue, --issue-url, --pr or --pr-url".into(),
                    );
                }
                Request::new("factory_task_link", params).of(factory)
            }
            TaskAction::Story { task } => {
                Request::new("factory_task_story", json!({ "task_id": task }))
                    .require("factory_task_story", "factory task story")
            }
        },
        Action::Backlog {
            action: BacklogAction::Reorder { factory, tasks },
        } => Request::new("factory_backlog_reorder", json!({ "task_ids": tasks })).of(factory),
        Action::Run { action } => match action {
            RunAction::Spawn {
                factory,
                task,
                role,
                reason,
                risks,
                decided,
            } => {
                let mut params = json!({ "task_id": task, "role_id": role });
                put(&mut params, "choice_reason", reason);
                put_list(&mut params, "risks", risks);
                put_list(&mut params, "decided", decided);
                Request::new("factory_run_spawn", params).of(factory)
            }
            RunAction::Resume {
                run,
                note,
                findings_file,
            } => {
                let mut params = json!({ "run_id": run });
                put(&mut params, "note", note);
                put(
                    &mut params,
                    "blocking_findings",
                    findings_file.as_ref().map(read_json_file).transpose()?,
                );
                Request::new("factory_run_resume", params)
            }
            RunAction::Stop { run, reason } => {
                let mut params = json!({ "run_id": run });
                put(&mut params, "reason", reason);
                Request::new("factory_run_stop", params)
            }
            RunAction::Report { factory, run } => {
                Request::new("factory_run_report", json!({ "run_id": run })).of(factory)
            }
            RunAction::Nudge { run } => Request::new("factory_run_nudge", json!({ "run_id": run })),
            RunAction::List { factory, task } => {
                let mut params = json!({});
                put(&mut params, "task_id", task);
                Request::new("factory_runs", params)
                    .of(factory)
                    .render(Render::Runs)
            }
        },
        Action::Review {
            action:
                ReviewAction::Spawn {
                    factory,
                    task,
                    role,
                    risks,
                    decided,
                },
        } => {
            let mut params = json!({ "task_id": task });
            put(&mut params, "role_id", role);
            put_list(&mut params, "risks", risks);
            put_list(&mut params, "decided", decided);
            Request::new("factory_review_spawn", params).of(factory)
        }
        Action::Roles { factory } => f("factory_roles", factory),
        Action::Decision {
            action:
                DecisionAction::Add {
                    factory,
                    text,
                    reason,
                    task,
                },
        } => {
            let mut params = json!({ "text": text });
            put(&mut params, "reason", reason);
            put(&mut params, "task_id", task);
            Request::new("factory_decision_record", params).of(factory)
        }
        Action::OwnerActions { action } => match action {
            OwnerActionAction::Add { factory, text } => {
                Request::new("factory_owner_action_add", json!({ "text": text })).of(factory)
            }
            OwnerActionAction::Done {
                factory,
                action,
                note,
            } => {
                let mut params = json!({ "action_id": action });
                put(&mut params, "note", note);
                Request::new("factory_owner_action_complete", params).of(factory)
            }
            OwnerActionAction::List { factory } => {
                f("factory_status", factory).render(Render::OwnerActions)
            }
        },
        Action::Lesson {
            action: LessonAction::Add { factory, text },
        } => Request::new("factory_lesson_record", json!({ "text": text })).of(factory),
        Action::Events {
            factory,
            after,
            limit,
        } => {
            let mut params = json!({});
            put(&mut params, "after_id", after);
            put(&mut params, "limit", limit);
            Request::new("factory_events", params)
                .of(factory)
                .render(Render::Events)
        }
        Action::Usage { factory } => f("factory_usage", factory),
        Action::Insights { factory } => f("factory_insights", factory),
        Action::Overview { since, text } => {
            let mut params = json!({});
            put(&mut params, "since", since);
            Request::new("factory_overview", params).render(if text {
                Render::Overview
            } else {
                Render::Json
            })
        }
        Action::Estimate {
            repo,
            tasks,
            risky,
            max_workers,
        } => {
            let mut r = Request::new(
                "factory_setup_estimate",
                json!({
                    "task_count": tasks,
                    "risky_count": risky,
                    "max_workers": max_workers,
                }),
            )
            .require("factory_setup_estimate", "factory estimate");
            r.repo = Some(repo);
            r
        }
        Action::Portfolio { since } => {
            let mut params = json!({});
            put(&mut params, "since", since);
            Request::new("factory_portfolio", params)
                .require("factory_portfolio", "factory portfolio")
        }
        Action::Proposal { action } => match action {
            ProposalAction::List { chat_session_id } => Request::new(
                "factory_proposal_list",
                json!({ "chat_session_id": chat_session_id }),
            )
            .render(Render::Proposals)
            .require("factory_proposal_list", "factory proposal list"),
            ProposalAction::Get { proposal } => {
                Request::new("factory_proposal_get", json!({ "id": proposal }))
                    .require("factory_proposal_get", "factory proposal get")
            }
            ProposalAction::Dismiss { proposal } => {
                Request::new("factory_proposal_dismiss", json!({ "id": proposal }))
                    .require("factory_proposal_dismiss", "factory proposal dismiss")
            }
            ProposalAction::ClearRefusal { chat_session_id } => Request::new(
                "factory_proposal_clear_refusal",
                json!({ "chat_session_id": chat_session_id }),
            )
            .require(
                "factory_proposal_clear_refusal",
                "factory proposal clear-refusal",
            ),
        },
        Action::DescribeReviewLoop { text, repo } => {
            let mut r = Request::new("factory_describe_review_loop", json!({ "text": text }))
                .require(
                    "factory_describe_review_loop",
                    "factory describe-review-loop",
                );
            r.repo = repo;
            r
        }
        Action::ReviewLoop {
            factory,
            task,
            run_round,
            accept,
            take_over,
            loop_file,
            clear_loop,
        } => {
            let answer = if run_round {
                Some("run_round")
            } else if accept {
                Some("accept")
            } else if take_over {
                Some("take_over")
            } else {
                None
            };
            match (answer, loop_file, clear_loop) {
                (Some(answer), _, _) => Request::new(
                    "factory_review_loop_answer",
                    json!({ "task_id": task, "answer": answer }),
                )
                .of(factory)
                .require("factory_review_loop_answer", "factory_review_loop_answer"),
                (None, Some(path), _) => Request::new(
                    "factory_review_loop_override",
                    json!({ "task_id": task, "review_loop": read_json_file(&path)? }),
                )
                .of(factory)
                .require(
                    "factory_review_loop_override",
                    "factory_review_loop_override",
                ),
                (None, None, true) => Request::new(
                    "factory_review_loop_override",
                    json!({ "task_id": task, "review_loop": null }),
                )
                .of(factory)
                .require(
                    "factory_review_loop_override",
                    "factory_review_loop_override",
                ),
                (None, None, false) => {
                    Request::new("factory_task_review_rounds", json!({ "task_id": task }))
                        .of(factory)
                        .require("factory_task_review_rounds", "factory_task_review_rounds")
                }
            }
        }
    })
}

/// `--permission`: the standing permissions a factory can be granted
/// (`FactoryPermissions`).
const PERMISSIONS: [&str; 5] = [
    "push_branches",
    "open_prs",
    "mark_ready",
    "merge_after_approval",
    "auto_approve_tasks",
];

/// `--delivery`: how a factory delivers completed tasks.
const DELIVERY_MODES: [&str; 2] = ["per-task-pr", "integration-branch"];

/// `--budget`: a finite USD amount, zero or more. A non-finite number would
/// reach the app as JSON `null`, which a settings patch reads as "clear".
fn parse_budget(text: &str) -> Result<f64, String> {
    let n: f64 = text
        .trim()
        .parse()
        .map_err(|_| format!("{text:?} is not a number"))?;
    if !n.is_finite() {
        return Err(format!("{text:?} is not a finite amount"));
    }
    if n < 0.0 {
        return Err("the budget cannot be negative".into());
    }
    Ok(n)
}

// ----- resolving names -----

/// A refusal the CLI makes itself, with an app-style `{code, message}`
/// so `--json` scripts can branch on it like an app error.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
struct Refusal {
    code: &'static str,
    message: String,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Refusal {}

/// Resolve `arg` against a list of `{id, name}` objects: an exact id
/// first, then a unique exact name. `what` (`factory`, `repository`) names
/// the kind in errors: `not_found` when nothing matches, `invalid` when
/// the name is shared.
fn resolve_id(list: &Value, arg: &str, what: &str) -> Result<String, Refusal> {
    let items = list.as_array().map(Vec::as_slice).unwrap_or_default();
    let str_of = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if items
        .iter()
        .any(|i| str_of(i, "id").as_deref() == Some(arg))
    {
        return Ok(arg.to_string());
    }
    let named: Vec<String> = items
        .iter()
        .filter(|i| str_of(i, "name").as_deref() == Some(arg))
        .filter_map(|i| str_of(i, "id"))
        .collect();
    match named.as_slice() {
        [id] => Ok(id.clone()),
        [] => Err(Refusal {
            code: "not_found",
            message: format!("no {what} with id or name {arg:?}"),
        }),
        ids => Err(Refusal {
            code: "invalid",
            message: format!(
                "{} {}ies are named {arg:?}; use an id: {}",
                ids.len(),
                what.strip_suffix('y').unwrap_or(what),
                ids.join(", ")
            ),
        }),
    }
}

// ----- errors -----

/// The CLI's message for an error, and the `{code, message}` object to
/// print on stdout with `--json`: the app's own, or the CLI's for errors
/// it raises itself (`not_found` / `invalid` for names, `invalid` for bad
/// input or files, `app_not_running`, `unavailable` for a broken socket,
/// `unsupported` for an app without factories).
fn explain(err: &(dyn Error + 'static), json: bool) -> (Option<Value>, String) {
    if let Some(r) = err.downcast_ref::<Refusal>() {
        return (json.then(|| json!(r)), r.message.clone());
    }
    let local = |code: &str| {
        let message = err.to_string();
        (
            json.then(|| json!({ "code": code, "message": message })),
            message.clone(),
        )
    };
    if err.downcast_ref::<discovery::DiscoveryError>().is_some() {
        return local("app_not_running");
    }
    let Some(call) = err.downcast_ref::<CallError>() else {
        // Bad flags, unreadable or non-JSON files, "nothing to change".
        return local("invalid");
    };
    match call {
        CallError::Server(e) if e.message.starts_with("Unknown method: factory_") => {
            let message = "the running Claudette app has no factory support; \
                           update the desktop app to use `claudette factory`"
                .to_string();
            let data = json.then(|| json!({ "code": "unsupported", "message": message }));
            (data, message)
        }
        CallError::Server(e) => (e.data.clone().filter(|_| json), e.message.clone()),
        CallError::Connect(_) | CallError::Transport(_) => local("unavailable"),
    }
}

// ----- run -----

pub async fn run(action: Action, json: bool) -> Result<(), Box<dyn Error>> {
    let caller = caller_from_env();
    match run_inner(action, json, caller.as_deref()).await {
        Ok(()) => Ok(()),
        Err(e) => {
            let (data, message) = explain(e.as_ref(), json);
            if let Some(data) = data {
                output::print_json(&data)?;
            }
            Err(message.into())
        }
    }
}

async fn run_inner(action: Action, json: bool, caller: Option<&str>) -> Result<(), Box<dyn Error>> {
    // D34: before anything else, so a refused call makes no IPC call.
    owner_guard(&action, caller)?;
    let req = request(action)?;
    let info = discovery::read_app_info()?;
    let render = req.render;
    let mut value = send(&info, req, caller).await?;
    if render == Render::Show {
        value = with_health(&info, value, caller).await?;
    }
    print!("{}", render::render(render, &value, json));
    Ok(())
}

/// The method that answers a factory's Overview, health included.
const OVERVIEW_METHOD: &str = "factory_get_overview";

/// `factory show`: put the factory's health (from [`OVERVIEW_METHOD`]) on
/// the status snapshot as `health`, for the "Health:" line and `--json`.
/// An app that predates the method answers "Unknown method": the snapshot
/// is returned as it was and prints as it always did. Any other error
/// fails the command, as it would for any call.
async fn with_health(
    app: &impl AppCall,
    mut snap: Value,
    caller: Option<&str>,
) -> Result<Value, Box<dyn Error>> {
    let Some(id) = snap.get("factory_id").and_then(Value::as_str) else {
        return Ok(snap);
    };
    let params = with_caller(OVERVIEW_METHOD, json!({ "factory_id": id }), caller);
    let overview = match app.call(OVERVIEW_METHOD, params).await {
        Ok(overview) => overview,
        Err(e) if is_unknown_method(e.as_ref(), OVERVIEW_METHOD) => return Ok(snap),
        Err(e) => return Err(e),
    };
    if let Some(health) = overview.get("health").filter(|h| h.is_object())
        && let Some(obj) = snap.as_object_mut()
    {
        obj.insert("health".into(), health.clone());
    }
    Ok(snap)
}

/// The app answered that it does not know `method`.
fn is_unknown_method(err: &(dyn Error + 'static), method: &str) -> bool {
    matches!(
        err.downcast_ref::<CallError>(),
        Some(CallError::Server(e)) if e.message == format!("Unknown method: {method}")
    )
}

/// A method only an app that knows drafts (`start: false`) lists.
const DRAFT_METHOD: &str = "factory_validate_setup";
/// A method only an app that knows delivery modes (`integration_branch`) lists.
const DELIVERY_MODE_METHOD: &str = "factory_link_pr";
/// A method only an app that knows factory proposals (`proposal_id`) lists.
const PROPOSAL_METHOD: &str = "factory_proposal_get";
const APP_TOO_OLD: &str = "app_too_old";

/// One IPC call to the running app (a fake in tests).
trait AppCall {
    async fn call(&self, method: &str, params: Value) -> Result<Value, Box<dyn Error>>;
}

impl AppCall for discovery::AppInfo {
    async fn call(&self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        Ok(ipc::call(self, method, params).await?)
    }
}

/// Resolve the request's names, check the app is new enough for it, and
/// send it.
async fn send(
    app: &impl AppCall,
    mut req: Request,
    caller: Option<&str>,
) -> Result<Value, Box<dyn Error>> {
    if !req.requires.is_empty() {
        let caps = app.call("capabilities", json!({})).await?;
        for &(method, feature) in &req.requires {
            let listed = caps["methods"]
                .as_array()
                .is_some_and(|m| m.iter().any(|v| v.as_str() == Some(method)));
            if !listed {
                return Err(Box::new(Refusal {
                    code: APP_TOO_OLD,
                    message: format!(
                        "the running app is too old for {feature}; restart or update it"
                    ),
                }));
            }
        }
    }
    if let Some(factory) = req.factory.take() {
        let list = app
            .call(
                "factory_list",
                with_caller("factory_list", json!({}), caller),
            )
            .await?;
        req.params["factory_id"] = json!(resolve_id(&list, &factory, "factory")?);
    }
    if let Some(repo) = req.repo.take() {
        let list = app.call("list_repositories", json!({})).await?;
        req.params["repository_id"] = json!(resolve_id(&list, &repo, "repository")?);
    }
    let params = with_caller(req.method, req.params, caller);
    app.call(req.method, params).await
}

// ----- D34: owner-only commands -----

/// Set in every agent session's environment (not in workspace terminals).
pub(crate) const SESSION_ENV: &str = "CLAUDETTE_SESSION_ID";
const OWNER_ONLY_MESSAGE: &str =
    "this action is the owner's; ask them in the factory's owner actions";

/// The agent session this CLI runs in, if any.
pub(crate) fn caller_from_env() -> Option<String> {
    std::env::var(SESSION_ENV)
        .ok()
        .filter(|s| !s.trim().is_empty())
}

/// The owner's calls: marking an owner action done, asking for changes to
/// a task, moving a task to `done`, completing or archiving, and changing
/// the budget, worker limit or recipe.
fn owner_only(action: &Action) -> bool {
    match action {
        Action::Complete { .. } | Action::Archive { .. } => true,
        Action::OwnerActions {
            action: OwnerActionAction::Done { .. },
        } => true,
        Action::Task {
            action: TaskAction::RequestChanges { .. },
        } => true,
        Action::ReviewLoop {
            run_round,
            accept,
            take_over,
            loop_file,
            clear_loop,
            ..
        } => *run_round || *accept || *take_over || loop_file.is_some() || *clear_loop,
        Action::Task {
            action: TaskAction::Move { stage, .. },
        } => stage.trim() == "done",
        Action::Proposal {
            action: ProposalAction::Dismiss { .. } | ProposalAction::ClearRefusal { .. },
        } => true,
        Action::Settings {
            max_workers,
            budget,
            clear_budget,
            recipe_file,
            permissions,
            clear_permissions,
            ..
        } => {
            max_workers.is_some()
                || budget.is_some()
                || *clear_budget
                || recipe_file.is_some()
                || !permissions.is_empty()
                || *clear_permissions
        }
        _ => false,
    }
}

/// Refuse an owner-only command run from an agent session. A guardrail so
/// a lead cannot approve its own work by shelling out; not a security
/// boundary (anything can unset the variable).
fn owner_guard(action: &Action, caller: Option<&str>) -> Result<(), Refusal> {
    if caller.is_some() && owner_only(action) {
        return Err(Refusal {
            code: "owner_only",
            message: OWNER_ONLY_MESSAGE.into(),
        });
    }
    Ok(())
}

/// Add the agent session as `caller_session_id` to a chat `send` or
/// `stop`, so the app knows it is not the owner's: an agent cannot start or
/// release the owner's hold on a lead's wakes. `caller` is
/// [`caller_from_env`].
pub(crate) fn with_agent_hint(mut params: Value, caller: Option<&str>) -> Value {
    if let Some(caller) = caller
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert("caller_session_id".into(), json!(caller));
    }
    params
}

/// Add the agent session as `caller_session_id` to a `factory_*` call's
/// params, so the app refuses owner-only calls from agents too (D34).
pub(crate) fn with_caller(method: &str, mut params: Value, caller: Option<&str>) -> Value {
    if let Some(caller) = caller
        && method.starts_with("factory_")
        && let Some(obj) = params.as_object_mut()
    {
        obj.insert("caller_session_id".into(), json!(caller));
    }
    params
}

#[cfg(test)]
mod tests;
