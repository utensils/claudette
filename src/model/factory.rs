//! Factory models: a lead session driving workers and reviewers through a
//! backlog of tasks. IO-free; `crate::db::factory` reads and writes them.
//!
//! Every enum serializes to the same snake_case string stored in SQLite, and
//! `as_str` / `FromStr` round-trip it.

use serde::{Deserialize, Serialize};

/// Returned when a stored or user-supplied string is not a known variant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseFactoryEnumError {
    pub kind: &'static str,
    pub value: String,
}

impl std::fmt::Display for ParseFactoryEnumError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "unknown {} value: {:?}", self.kind, self.value)
    }
}

impl std::error::Error for ParseFactoryEnumError {}

macro_rules! string_enum {
    (
        $(#[$meta:meta])*
        $name:ident { $($(#[$vmeta:meta])* $variant:ident => $text:literal),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($(#[$vmeta])* $variant),+
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            pub fn as_str(&self) -> &'static str {
                match self {
                    $($name::$variant => $text),+
                }
            }
        }

        impl std::str::FromStr for $name {
            type Err = ParseFactoryEnumError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $($text => Ok($name::$variant),)+
                    _ => Err(ParseFactoryEnumError {
                        kind: stringify!($name),
                        value: s.to_string(),
                    }),
                }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}
pub(crate) use string_enum;

string_enum! {
    /// `factories.status`.
    FactoryStatus {
        Active => "active",
        Paused => "paused",
        Completed => "completed",
        Archived => "archived",
    }
}

string_enum! {
    /// `factories.delivery_mode`: whether each task opens its own PR or all
    /// verified tasks land onto one shared integration branch for a single PR.
    #[derive(Default)]
    DeliveryMode {
        #[default]
        PerTaskPr => "per_task_pr",
        IntegrationBranch => "integration_branch",
    }
}

string_enum! {
    /// `factory_tasks.stage`: the board column.
    TaskStage {
        Backlog => "backlog",
        InFlight => "in_flight",
        InReview => "in_review",
        AwaitingApproval => "awaiting_approval",
        Done => "done",
    }
}

string_enum! {
    /// `factory_tasks.risk`.
    TaskRisk {
        Routine => "routine",
        Risky => "risky",
    }
}

string_enum! {
    /// `factory_runs.role_kind`, and the `kind` of a recipe role.
    RoleKind {
        Lead => "lead",
        Implement => "implement",
        Review => "review",
        MergeReview => "merge_review",
        Fix => "fix",
    }
}

string_enum! {
    /// `factory_runs.status`.
    RunStatus {
        Queued => "queued",
        Running => "running",
        NeedsAttention => "needs_attention",
        Completed => "completed",
        Failed => "failed",
        Stopped => "stopped",
        TimedOut => "timed_out",
    }
}

string_enum! {
    /// `factory_leases.kind`.
    LeaseKind {
        Task => "task",
        Workspace => "workspace",
        Session => "session",
        HotFile => "hot_file",
    }
}

string_enum! {
    /// `factory_events.kind`.
    FactoryEventKind {
        StageChanged => "stage_changed",
        Decision => "decision",
        OwnerAction => "owner_action",
        OwnerActionDone => "owner_action_done",
        Lesson => "lesson",
        RunSpawned => "run_spawned",
        RunSettled => "run_settled",
        Note => "note",
    }
}

string_enum! {
    /// `WorkerReport.status`.
    WorkerReportStatus {
        Completed => "completed",
        Blocked => "blocked",
        NeedsDecision => "needs_decision",
    }
}

string_enum! {
    /// `ReviewerReport.verdict`.
    ReviewVerdict {
        Approve => "approve",
        ChangesRequested => "changes_requested",
    }
}

/// Standing permissions the owner grants at creation (`factories.permissions_json`).
/// Everything defaults to off, so merging stays a human approval.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct FactoryPermissions {
    pub push_branches: bool,
    pub open_prs: bool,
    pub mark_ready: bool,
    pub merge_after_approval: bool,
    /// Automatically approve tasks once review passes so they do not wait on a
    /// human approval click. In `per_task_pr` mode without `merge_after_approval`,
    /// the state machine moves them straight to `done`; in `integration_branch`
    /// mode (or with `merge_after_approval`), the lead can merge and finish them
    /// without waiting for an owner click.
    pub auto_approve_tasks: bool,
}

/// Who runs a role: a backend, model and effort. Any field left out means
/// "the backend's or app's default".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeAgent {
    #[serde(alias = "backend", alias = "agent")]
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// A review role's member only: this reviewer's own prompt, in place of
    /// the role's. Left out when unset, so recipes without one serialize as
    /// they always did.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<PromptSource>,
}

/// Where a role's brief comes from. Exactly which combination is valid, and
/// how `append` composes, is resolved by `crate::factory::recipe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PromptSource {
    pub skill: Option<String>,
    pub command: Option<String>,
    pub inline: Option<String>,
    pub builtin: Option<String>,
    pub append: Option<String>,
}

/// The run that merges several reviewers' findings into one list.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeMerge {
    pub agent: RecipeAgent,
    pub prompt: PromptSource,
}

fn default_role_kind() -> RoleKind {
    RoleKind::Implement
}

/// One kind of work in a recipe: who does it and how they are briefed.
/// More than one entry in `agents` means the role fans out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeRole {
    pub id: String,
    pub kind: RoleKind,
    pub label: String,
    pub agents: Vec<RecipeAgent>,
    pub merge: Option<RecipeMerge>,
    pub prompt: PromptSource,
    pub permission: String,
    pub timeout_minutes: Option<u32>,
    pub fallback: Vec<RecipeAgent>,
    pub use_when: String,
    /// A review role only: how many rounds run and what happens after.
    /// Unset means one review round and one fix round, by the lead brief.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review_loop: Option<super::factory_review_loop::ReviewLoop>,
}

impl Default for RecipeRole {
    fn default() -> Self {
        Self {
            id: String::new(),
            kind: default_role_kind(),
            label: String::new(),
            agents: Vec::new(),
            merge: None,
            prompt: PromptSource::default(),
            permission: String::new(),
            timeout_minutes: None,
            fallback: Vec::new(),
            use_when: String::new(),
            review_loop: None,
        }
    }
}

/// A factory's roles plus the owner's guidance for choosing between them
/// (`factories.recipe_json`). Copied into the factory at creation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recipe {
    pub roles: Vec<RecipeRole>,
    pub guidance: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_lua: Option<String>,
}

/// A row of `factories`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Factory {
    pub id: String,
    pub repository_id: String,
    pub lead_workspace_id: String,
    #[serde(default)]
    pub lead_session_id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub recipe: Recipe,
    #[serde(default)]
    pub permissions: FactoryPermissions,
    pub max_workers: i64,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    pub status: FactoryStatus,
    pub next_decision_seq: i64,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub delivery_mode: DeliveryMode,
    #[serde(default)]
    pub integration_branch: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
}

/// A row of `factory_tasks`: one card on the board.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryTask {
    pub id: String,
    pub factory_id: String,
    pub title: String,
    #[serde(default)]
    pub spec: String,
    #[serde(default)]
    pub acceptance: Vec<String>,
    #[serde(default)]
    pub out_of_scope: String,
    pub stage: TaskStage,
    #[serde(default)]
    pub blocked_reason: Option<String>,
    pub risk: TaskRisk,
    /// Ids of tasks that must reach `done` first.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Repo-relative paths this task expects to edit.
    #[serde(default)]
    pub hot_files: Vec<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub issue_number: Option<i64>,
    #[serde(default)]
    pub issue_url: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
    /// Optional explicit implement role id for deterministic scheduling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implement_role: Option<String>,
    /// Optional explicit review role id for deterministic scheduling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_role: Option<String>,
    #[serde(default)]
    pub sort_order: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// A row of `factory_runs`: one agent launch for a role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryRun {
    pub id: String,
    pub factory_id: String,
    /// NULL for the lead's own run.
    #[serde(default)]
    pub task_id: Option<String>,
    /// The recipe role id.
    pub role: String,
    pub role_kind: RoleKind,
    #[serde(default)]
    pub parent_run_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub chat_session_id: Option<String>,
    #[serde(default)]
    pub backend_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub permission: Option<String>,
    pub status: RunStatus,
    #[serde(default)]
    pub choice_reason: Option<String>,
    #[serde(default)]
    pub deadline_at: Option<String>,
    /// The validated `WorkerReport` or `ReviewerReport`, depending on role.
    #[serde(default)]
    pub report: Option<serde_json::Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    pub created_at: String,
    /// When the run's agent last produced output, as flushed by the
    /// supervisor; also stamped when the run starts or resumes. `None` on
    /// rows from before it existed: see [`FactoryRun::activity_at`].
    #[serde(default)]
    pub last_activity_at: Option<String>,
}

impl FactoryRun {
    /// When the run was last known to be doing something:
    /// `last_activity_at`, else `started_at`, else `created_at`.
    pub fn activity_at(&self) -> &str {
        self.last_activity_at
            .as_deref()
            .or(self.started_at.as_deref())
            .unwrap_or(&self.created_at)
    }
}

/// A row of `factory_leases`. For `HotFile`, `resource` is
/// `<repository_id>:<repo-relative path>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryLease {
    pub kind: LeaseKind,
    pub resource: String,
    pub factory_id: String,
    pub run_id: String,
    pub acquired_at: String,
}

/// A row of the append-only `factory_events` log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryEvent {
    pub id: i64,
    pub factory_id: String,
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub run_id: Option<String>,
    pub kind: FactoryEventKind,
    /// Decision number (D1, D2, ...). Set only for `Decision` events.
    #[serde(default)]
    pub seq: Option<i64>,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub data: Option<serde_json::Value>,
    pub created_at: String,
}

/// One check a worker ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportCheck {
    pub command: String,
    pub passed: bool,
    pub summary: String,
}

/// A worker's final report. Wire shape matches SSK's `WORKER_REPORT_SCHEMA`
/// (`scripts/lead-dispatch/schemas.mjs`), including its camelCase `prUrl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkerReport {
    pub status: WorkerReportStatus,
    #[serde(rename = "prUrl")]
    pub pr_url: Option<String>,
    pub branch: String,
    pub checks: Vec<ReportCheck>,
    pub decisions: Vec<String>,
    pub unverified: Vec<String>,
    pub summary: String,
    /// A fix run in a review loop: what became of each ledger finding it
    /// was sent, by id. Absent (the usual case, and every report written
    /// before loops) means unknown: the findings stay open until the next
    /// review round judges them.
    #[serde(
        default,
        rename = "findingsAddressed",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub findings_addressed: Vec<FindingAddressed>,
    /// The task's acceptance bullets (0-based indices) the worker verified.
    /// Optional: reports from before it existed, or that leave it out,
    /// still validate. Left out when empty, so they serialize unchanged.
    #[serde(
        default,
        rename = "acceptanceMet",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub acceptance_met: Vec<usize>,
}

/// What a fix run did about one ledger finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddressedOutcome {
    Fixed,
    Declined,
}

/// One entry of a worker report's `findingsAddressed`. Unknown keys (a
/// worker that adds `path` or `note`) are ignored, not refused: a fix
/// report must never fail validation over its bookkeeping.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingAddressed {
    /// The ledger finding's id, as the fix brief listed it.
    pub id: String,
    pub outcome: AddressedOutcome,
    /// Why, for a declined finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// How much a review finding matters. `P0` is the most severe; the order of
/// the variants is the order of severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum FindingPriority {
    P0,
    P1,
    P2,
    P3,
}

/// One blocking review finding.
///
/// `priority` and `category` are optional so reports stored before they
/// existed still load. `raised_by` and `sources` appear only in a merged
/// report (a `merge_review` run's): the reviewers that raised the finding
/// and the ids of their findings it stands for.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockingFinding {
    pub path: String,
    pub line: Option<i64>,
    pub scenario: String,
    pub fix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<FindingPriority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, rename = "raisedBy", skip_serializing_if = "Vec::is_empty")]
    pub raised_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<String>,
}

/// A reviewer's finding a merged report left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DroppedFinding {
    /// The id of the reviewer's finding.
    pub source: String,
    pub reason: String,
}

/// A risk the lead asked the reviewer to examine, and what they found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RiskChecked {
    pub risk: String,
    pub status: String,
}

/// A reviewer's final report. Wire shape matches SSK's
/// `REVIEWER_REPORT_SCHEMA`, including its camelCase `risksChecked`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewerReport {
    pub verdict: ReviewVerdict,
    pub blocking: Vec<BlockingFinding>,
    pub nits: Vec<String>,
    #[serde(rename = "risksChecked")]
    pub risks_checked: Vec<RiskChecked>,
    pub summary: String,
    /// Merged reports only: the reviewers' findings left out, with reasons.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dropped: Vec<DroppedFinding>,
    /// The task's acceptance bullets (0-based indices) the reviewer
    /// verified. Optional and left out when empty, like `dropped`.
    #[serde(
        default,
        rename = "acceptanceMet",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub acceptance_met: Vec<usize>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::str::FromStr;

    fn round_trips<T>(all: &[T])
    where
        T: Copy + PartialEq + std::fmt::Debug + FromStr + Serialize + for<'de> Deserialize<'de>,
        T: AsStr,
        <T as FromStr>::Err: std::fmt::Debug,
    {
        for v in all {
            let text = v.text();
            assert_eq!(T::from_str(text).unwrap(), *v);
            assert_eq!(serde_json::to_string(v).unwrap(), format!("\"{text}\""));
            assert_eq!(
                serde_json::from_str::<T>(&format!("\"{text}\"")).unwrap(),
                *v
            );
        }
        assert!(T::from_str("not_a_variant").is_err());
    }

    trait AsStr {
        fn text(&self) -> &'static str;
    }
    macro_rules! as_str_impl {
        ($($t:ty),+) => { $(impl AsStr for $t { fn text(&self) -> &'static str { self.as_str() } })+ };
    }
    as_str_impl!(
        FactoryStatus,
        DeliveryMode,
        TaskStage,
        TaskRisk,
        RoleKind,
        RunStatus,
        LeaseKind,
        FactoryEventKind,
        WorkerReportStatus,
        ReviewVerdict
    );

    #[test]
    fn every_enum_round_trips_string_and_variant() {
        round_trips(FactoryStatus::ALL);
        round_trips(DeliveryMode::ALL);
        round_trips(TaskStage::ALL);
        round_trips(TaskRisk::ALL);
        round_trips(RoleKind::ALL);
        round_trips(RunStatus::ALL);
        round_trips(LeaseKind::ALL);
        round_trips(FactoryEventKind::ALL);
        round_trips(WorkerReportStatus::ALL);
        round_trips(ReviewVerdict::ALL);
        assert_eq!(DeliveryMode::default(), DeliveryMode::PerTaskPr);
    }

    #[test]
    fn enum_strings_match_the_sql_vocabulary() {
        fn names<T: AsStr>(all: &[T]) -> String {
            all.iter().map(|v| v.text()).collect::<Vec<_>>().join("|")
        }
        assert_eq!(
            names(FactoryStatus::ALL),
            "active|paused|completed|archived"
        );
        assert_eq!(names(DeliveryMode::ALL), "per_task_pr|integration_branch");
        assert_eq!(
            names(TaskStage::ALL),
            "backlog|in_flight|in_review|awaiting_approval|done"
        );
        assert_eq!(names(TaskRisk::ALL), "routine|risky");
        assert_eq!(
            names(RoleKind::ALL),
            "lead|implement|review|merge_review|fix"
        );
        assert_eq!(
            names(RunStatus::ALL),
            "queued|running|needs_attention|completed|failed|stopped|timed_out"
        );
        assert_eq!(names(LeaseKind::ALL), "task|workspace|session|hot_file");
        assert_eq!(
            names(FactoryEventKind::ALL),
            "stage_changed|decision|owner_action|owner_action_done|lesson|run_spawned|run_settled|note"
        );
        assert_eq!(
            names(WorkerReportStatus::ALL),
            "completed|blocked|needs_decision"
        );
        assert_eq!(names(ReviewVerdict::ALL), "approve|changes_requested");
    }

    #[test]
    fn recipe_with_only_empty_roles_parses() {
        let recipe: Recipe = serde_json::from_str(r#"{"roles": []}"#).unwrap();
        assert_eq!(recipe, Recipe::default());
        assert_eq!(recipe.workflow_lua, None);
        // `workflow_lua: None` is omitted from serialized JSON for backward compatibility.
        let value = serde_json::to_value(&recipe).unwrap();
        assert!(value.get("workflow_lua").is_none());

        let with_lua: Recipe =
            serde_json::from_str(r#"{"roles": [], "workflow_lua": "return {}"}"#).unwrap();
        assert_eq!(with_lua.workflow_lua.as_deref(), Some("return {}"));
        let round_trip: Recipe =
            serde_json::from_str(&serde_json::to_string(&with_lua).unwrap()).unwrap();
        assert_eq!(round_trip, with_lua);
    }

    #[test]
    fn recipe_role_tolerates_missing_optional_fields() {
        let recipe: Recipe = serde_json::from_str(
            r#"{"roles": [{"id": "review", "kind": "review",
                "agents": [{"backend_id": "codex_native", "effort": "high"}, {}],
                "merge": {"agent": {"backend_id": "anthropic"}, "prompt": {"builtin": "merge-reviews"}},
                "prompt": {"skill": "pr-review", "append": "builtin:reviewer-brief"},
                "permission": "review", "timeout_minutes": 20}],
              "guidance": "Never review with the author's family."}"#,
        )
        .unwrap();
        let role = &recipe.roles[0];
        assert_eq!(role.kind, RoleKind::Review);
        assert_eq!(role.agents.len(), 2);
        assert_eq!(role.agents[1], RecipeAgent::default());
        assert_eq!(
            role.merge.as_ref().unwrap().agent.backend_id.as_deref(),
            Some("anthropic")
        );
        assert_eq!(role.timeout_minutes, Some(20));
        assert!(role.fallback.is_empty());
        assert_eq!(role.use_when, "");
    }

    #[test]
    fn recipe_agent_accepts_the_design_spelling_backend() {
        let agent: RecipeAgent =
            serde_json::from_str(r#"{"backend": "codex_native", "model": "m"}"#).unwrap();
        assert_eq!(agent.backend_id.as_deref(), Some("codex_native"));
        assert_eq!(agent.model.as_deref(), Some("m"));
        // Serialization keeps the canonical name.
        assert_eq!(
            serde_json::to_value(&agent).unwrap()["backend_id"],
            "codex_native"
        );
        // Both spellings at once are ambiguous and rejected, not silently merged.
        assert!(
            serde_json::from_str::<RecipeAgent>(r#"{"backend": "a", "backend_id": "b"}"#).is_err()
        );
    }

    #[test]
    fn permissions_default_to_off() {
        let p: FactoryPermissions = serde_json::from_str("{}").unwrap();
        assert_eq!(p, FactoryPermissions::default());
        assert!(!p.merge_after_approval);
    }

    // Shapes taken from SSK's lead-dispatch tests and schemas.
    const WORKER_EXAMPLE: &str = r#"{"status":"completed","prUrl":null,"branch":"test",
        "checks":[{"command":"make check","passed":true,"summary":"ok"}],
        "decisions":[],"unverified":[],"summary":"done"}"#;
    const REVIEWER_EXAMPLE: &str = r#"{"verdict":"changes_requested",
        "blocking":[{"path":"src/a.rs","line":12,"scenario":"s","fix":"f"},
                    {"path":"src/b.rs","line":null,"scenario":"s","fix":"f"}],
        "nits":["n"],"risksChecked":[{"risk":"migrations","status":"ok"}],"summary":"x"}"#;

    #[test]
    fn worker_report_accepts_the_ssk_shape_and_round_trips() {
        let report: WorkerReport = serde_json::from_str(WORKER_EXAMPLE).unwrap();
        assert_eq!(report.status, WorkerReportStatus::Completed);
        assert!(report.checks[0].passed);
        let back = serde_json::to_value(&report).unwrap();
        assert_eq!(
            back,
            serde_json::from_str::<serde_json::Value>(WORKER_EXAMPLE).unwrap()
        );
    }

    #[test]
    fn reviewer_report_accepts_the_ssk_shape_and_round_trips() {
        let report: ReviewerReport = serde_json::from_str(REVIEWER_EXAMPLE).unwrap();
        assert_eq!(report.verdict, ReviewVerdict::ChangesRequested);
        assert_eq!(report.blocking[1].line, None);
        assert_eq!(report.risks_checked[0].risk, "migrations");
        let back = serde_json::to_value(&report).unwrap();
        assert_eq!(
            back,
            serde_json::from_str::<serde_json::Value>(REVIEWER_EXAMPLE).unwrap()
        );
    }

    fn with_extra(json: &str, pointer: &str) -> String {
        let mut value: serde_json::Value = serde_json::from_str(json).unwrap();
        value
            .pointer_mut(pointer)
            .unwrap()
            .as_object_mut()
            .unwrap()
            .insert("extra".into(), serde_json::Value::Bool(true));
        value.to_string()
    }

    #[test]
    fn reports_reject_unknown_fields_at_every_level() {
        assert!(serde_json::from_str::<WorkerReport>(&with_extra(WORKER_EXAMPLE, "")).is_err());
        assert!(
            serde_json::from_str::<WorkerReport>(&with_extra(WORKER_EXAMPLE, "/checks/0")).is_err()
        );
        assert!(serde_json::from_str::<ReviewerReport>(&with_extra(REVIEWER_EXAMPLE, "")).is_err());
        assert!(
            serde_json::from_str::<ReviewerReport>(&with_extra(REVIEWER_EXAMPLE, "/blocking/0"))
                .is_err()
        );
        assert!(
            serde_json::from_str::<ReviewerReport>(&with_extra(
                REVIEWER_EXAMPLE,
                "/risksChecked/0"
            ))
            .is_err()
        );
    }

    #[test]
    fn a_report_stored_before_the_panel_fields_loads_and_serializes_unchanged() {
        // REVIEWER_EXAMPLE is the shape every stored report has today.
        let report: ReviewerReport = serde_json::from_str(REVIEWER_EXAMPLE).unwrap();
        assert!(report.dropped.is_empty());
        let first = &report.blocking[0];
        assert_eq!((first.priority, first.category.as_deref()), (None, None));
        assert!(first.raised_by.is_empty() && first.sources.is_empty());
        let back = serde_json::to_value(&report).unwrap();
        for key in ["priority", "category", "raisedBy", "sources"] {
            assert!(back["blocking"][0].get(key).is_none(), "{key} written");
        }
        assert!(back.get("dropped").is_none());
    }

    #[test]
    fn the_panel_fields_round_trip_under_their_wire_names() {
        let json = serde_json::json!({
            "verdict": "changes_requested",
            "blocking": [{
                "path": "src/a.rs", "line": 4, "scenario": "s", "fix": "f",
                "priority": "P1", "category": "regression",
                "raisedBy": ["codex/gpt", "claude/opus"],
                "sources": ["codex/gpt-1", "claude/opus-2"],
            }],
            "nits": [], "risksChecked": [], "summary": "x",
            "dropped": [{ "source": "codex/gpt-2", "reason": "no failure scenario" }],
        });
        let report: ReviewerReport = serde_json::from_value(json.clone()).unwrap();
        let finding = &report.blocking[0];
        assert_eq!(finding.priority, Some(FindingPriority::P1));
        assert_eq!(finding.category.as_deref(), Some("regression"));
        assert_eq!(finding.raised_by, ["codex/gpt", "claude/opus"]);
        assert_eq!(finding.sources, ["codex/gpt-1", "claude/opus-2"]);
        assert_eq!(report.dropped[0].source, "codex/gpt-2");
        assert_eq!(serde_json::to_value(&report).unwrap(), json);
        // P0 is the most severe.
        assert!(FindingPriority::P0 < FindingPriority::P3);
    }

    #[test]
    fn the_panel_fields_reject_unknown_values_and_fields() {
        let with = |pointer: &str, key: &str, value: serde_json::Value| {
            let mut v: serde_json::Value = serde_json::from_str(REVIEWER_EXAMPLE).unwrap();
            v.pointer_mut(pointer)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert(key.into(), value);
            serde_json::from_value::<ReviewerReport>(v)
        };
        assert!(with("/blocking/0", "priority", "P2".into()).is_ok());
        assert!(with("/blocking/0", "priority", "P4".into()).is_err());
        assert!(with("/blocking/0", "priority", "high".into()).is_err());
        let dropped = |extra: bool| {
            let mut entry = serde_json::json!({ "source": "a-1", "reason": "r" });
            if extra {
                entry["extra"] = true.into();
            }
            with("", "dropped", serde_json::json!([entry]))
        };
        assert!(dropped(false).is_ok());
        assert!(dropped(true).is_err());
    }

    #[test]
    fn acceptance_met_is_optional_and_round_trips_under_its_wire_name() {
        // Old reports (no field) validate and serialize without it.
        let worker: WorkerReport = serde_json::from_str(WORKER_EXAMPLE).unwrap();
        assert!(worker.acceptance_met.is_empty());
        assert!(
            serde_json::to_value(&worker)
                .unwrap()
                .get("acceptanceMet")
                .is_none()
        );
        let reviewer: ReviewerReport = serde_json::from_str(REVIEWER_EXAMPLE).unwrap();
        assert!(reviewer.acceptance_met.is_empty());
        // With it: kept, under the camelCase name.
        let mut w: serde_json::Value = serde_json::from_str(WORKER_EXAMPLE).unwrap();
        w["acceptanceMet"] = serde_json::json!([0, 2]);
        let worker: WorkerReport = serde_json::from_value(w.clone()).unwrap();
        assert_eq!(worker.acceptance_met, [0, 2]);
        assert_eq!(serde_json::to_value(&worker).unwrap(), w);
        let mut r: serde_json::Value = serde_json::from_str(REVIEWER_EXAMPLE).unwrap();
        r["acceptanceMet"] = serde_json::json!([1]);
        let reviewer: ReviewerReport = serde_json::from_value(r.clone()).unwrap();
        assert_eq!(reviewer.acceptance_met, [1]);
        assert_eq!(serde_json::to_value(&reviewer).unwrap(), r);
        // The snake_case spelling is still an unknown field.
        let mut bad: serde_json::Value = serde_json::from_str(WORKER_EXAMPLE).unwrap();
        bad["acceptance_met"] = serde_json::json!([0]);
        assert!(serde_json::from_value::<WorkerReport>(bad).is_err());
        // Not a list of indices: refused.
        let mut bad: serde_json::Value = serde_json::from_str(WORKER_EXAMPLE).unwrap();
        bad["acceptanceMet"] = serde_json::json!(["first"]);
        assert!(serde_json::from_value::<WorkerReport>(bad).is_err());
    }

    #[test]
    fn reports_reject_values_outside_their_enums() {
        let bad = WORKER_EXAMPLE.replace("\"completed\"", "\"broken\"");
        assert!(serde_json::from_str::<WorkerReport>(&bad).is_err());
        let bad = REVIEWER_EXAMPLE.replace("changes_requested", "maybe");
        assert!(serde_json::from_str::<ReviewerReport>(&bad).is_err());
    }

    /// A `factories.recipe_json` value as the release before review loops
    /// wrote it (captured from that code, not generated by this one). It
    /// must load and save back byte for byte: users upgrade in place.
    const SAVED_RECIPE_JSON: &str = r#"{"roles":[{"id":"lead","kind":"lead","label":"Lead","agents":[{"backend_id":"anthropic","model":"opus","effort":null}],"merge":null,"prompt":{"skill":null,"command":null,"inline":null,"builtin":"lead","append":null},"permission":"full","timeout_minutes":null,"fallback":[],"use_when":"Always."},{"id":"review","kind":"review","label":"Review","agents":[{"backend_id":null,"model":null,"effort":null},{"backend_id":"codex","model":"gpt-x","effort":"high"}],"merge":{"agent":{"backend_id":"anthropic","model":null,"effort":null},"prompt":{"skill":null,"command":null,"inline":null,"builtin":"merge-reviews","append":null}},"prompt":{"skill":null,"command":"review-pr","inline":null,"builtin":null,"append":"builtin:reviewer-brief"},"permission":"review","timeout_minutes":20,"fallback":[{"backend_id":"codex","model":null,"effort":null}],"use_when":"Every change."}],"guidance":"Review once."}"#;

    #[test]
    fn a_saved_recipe_json_round_trips_byte_for_byte() {
        let recipe: Recipe = serde_json::from_str(SAVED_RECIPE_JSON).unwrap();
        assert_eq!(serde_json::to_string(&recipe).unwrap(), SAVED_RECIPE_JSON);
    }

    /// A fix report's `findingsAddressed` entries may carry keys the
    /// schema does not name: they are ignored, never a failed report.
    #[test]
    fn findings_addressed_ignores_unknown_keys() {
        let report: WorkerReport = serde_json::from_value(serde_json::json!({
            "status": "completed", "prUrl": null, "branch": "b", "checks": [],
            "decisions": [], "unverified": [], "summary": "s",
            "findingsAddressed": [
                {"id": "F1-1", "outcome": "fixed", "path": "src/a.rs", "note": "done"}
            ]
        }))
        .unwrap();
        assert_eq!(
            report.findings_addressed,
            [FindingAddressed {
                id: "F1-1".into(),
                outcome: AddressedOutcome::Fixed,
                reason: None,
            }]
        );
    }
}
