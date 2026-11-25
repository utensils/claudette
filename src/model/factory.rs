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
        $name:ident { $($variant:ident => $text:literal),+ $(,)? }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name {
            $($variant),+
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
}

/// Who runs a role: a backend, model and effort. Any field left out means
/// "the backend's or app's default".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecipeAgent {
    #[serde(alias = "backend")]
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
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
}

/// One blocking review finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlockingFinding {
    pub path: String,
    pub line: Option<i64>,
    pub scenario: String,
    pub fix: String,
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
        round_trips(TaskStage::ALL);
        round_trips(TaskRisk::ALL);
        round_trips(RoleKind::ALL);
        round_trips(RunStatus::ALL);
        round_trips(LeaseKind::ALL);
        round_trips(FactoryEventKind::ALL);
        round_trips(WorkerReportStatus::ALL);
        round_trips(ReviewVerdict::ALL);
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
    fn reports_reject_values_outside_their_enums() {
        let bad = WORKER_EXAMPLE.replace("\"completed\"", "\"broken\"");
        assert!(serde_json::from_str::<WorkerReport>(&bad).is_err());
        let bad = REVIEWER_EXAMPLE.replace("changes_requested", "maybe");
        assert!(serde_json::from_str::<ReviewerReport>(&bad).is_err());
    }
}
