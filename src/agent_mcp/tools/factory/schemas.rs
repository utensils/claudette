//! The factory tools' `tools/list` entries: names, descriptions, input
//! schemas and the documented example arguments. Authorization is in the
//! parent module.

use serde_json::{Value, json};

use super::*;

/// One tool as `tools/list` shows it, plus the example arguments the docs
/// and tests use. Ids in examples are placeholders: `<task_id>`, `<run_id>`.
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    pub input_schema: Value,
    pub example: Value,
}

impl ToolDef {
    /// The MCP `tools/list` entry.
    pub fn listing(&self) -> Value {
        json!({
            "name": self.name,
            "description": self.description,
            "inputSchema": self.input_schema,
        })
    }
}

/// An object schema. Unknown fields are refused when the arguments are
/// parsed (`deny_unknown_fields`), not declared here: some model APIs reject
/// `additionalProperties` in tool schemas, and the server's other tools do
/// not use it either.
fn object(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
    })
}

fn string_list(description: &str) -> Value {
    json!({ "type": "array", "items": { "type": "string" }, "description": description })
}

const TASK_ID_DESC: &str = "A task id from factory_status.";
const RUN_ID_DESC: &str = "A run id from factory_status or run_spawn.";

pub(super) fn worker_report_example() -> Value {
    json!({
        "status": "completed",
        "prUrl": null,
        "branch": "feature/example",
        "checks": [{ "command": "make test", "passed": true, "summary": "ok. 12 passed" }],
        "decisions": ["Kept the old flag as an alias."],
        "unverified": ["Windows"],
        "summary": "Added the export button and its test."
    })
}

fn reviewer_report_example() -> Value {
    json!({
        "verdict": "changes_requested",
        "blocking": [{
            "path": "src/orders/refund.rs",
            "line": 42,
            "scenario": "A second refund of the same order passes the guard.",
            "fix": "Check the refund state inside the insert's transaction."
        }],
        "nits": [],
        "risksChecked": [{ "risk": "double refunds", "status": "problem" }],
        "summary": "One blocking defect in the refund guard."
    })
}

/// Every factory tool, lead tools first.
pub fn definitions() -> Vec<ToolDef> {
    vec![
        ToolDef {
            name: FACTORY_STATUS,
            description: "Read your factory's state: every stage with its tasks, the active runs, \
                          open owner actions, recent decisions and spend. Call it first in every \
                          session and after a context reset; it is the source of truth.",
            input_schema: object(json!({}), &[]),
            example: json!({}),
        },
        ToolDef {
            name: TASK_CREATE,
            description: "Add a task to your factory's backlog. Returns its id. Write a spec a \
                          worker can finish alone, with acceptance bullets that can each be \
                          checked.",
            input_schema: object(
                json!({
                    "title": { "type": "string", "description": "Short title." },
                    "spec": { "type": "string", "description": "The behaviour wanted, what to read, what not to touch." },
                    "acceptance": string_list("Acceptance bullets, each checkable."),
                    "out_of_scope": { "type": "string", "description": "What the task must not do." },
                    "risk": { "type": "string", "enum": ["routine", "risky"], "description": "risky for stored data, contracts, permissions, lifecycle, destructive or platform-specific changes." },
                    "depends_on": string_list("Ids of tasks of this factory that must be done first."),
                    "hot_files": string_list("Repo-relative paths only this task may edit while it runs."),
                    "implement_role": { "type": "string", "description": "Optional implement role id from roles for automatic scheduling; defaults by risk." },
                    "review_role": { "type": "string", "description": "Optional review role id from roles for automatic review; defaults by risk." },
                }),
                &["title"],
            ),
            example: json!({
                "title": "Add CSV export",
                "spec": "Add an Export button to the orders page that downloads the visible rows as CSV.",
                "acceptance": ["The file has one row per visible order", "A test covers an empty list"],
                "risk": "routine",
                "hot_files": ["src/orders/page.tsx"]
            }),
        },
        ToolDef {
            name: TASK_UPDATE,
            description: "Change a task of your factory. Pass only what changes: its definition \
                          (title, spec, acceptance, out_of_scope, risk, depends_on, hot_files), \
                          its links (issue_number/issue_url, pr_number/pr_url), block it with \
                          blocked_reason or clear that with unblock, or move it with stage. They \
                          apply in that order; on an error the message says what was applied. \
                          Moving to done is refused (approval_required) until the owner has \
                          completed an owner action for the task and none for it is open; a \
                          move to done applies first, so a refused one changes nothing. A move \
                          to in_flight is refused with review_round_cap while the task's review \
                          loop waits on the owner's answer.",
            input_schema: object(
                json!({
                    "task_id": { "type": "string", "description": TASK_ID_DESC },
                    "title": { "type": "string" },
                    "spec": { "type": "string" },
                    "acceptance": string_list("Replaces the acceptance bullets."),
                    "out_of_scope": { "type": "string" },
                    "risk": { "type": "string", "enum": ["routine", "risky"] },
                    "depends_on": string_list("Replaces the dependencies: ids of tasks of this factory."),
                    "hot_files": string_list("Replaces the hot files."),
                    "implement_role": { "type": "string", "description": "Sets (or with empty string clears) the implement role id used by automatic scheduling." },
                    "review_role": { "type": "string", "description": "Sets (or with empty string clears) the review role id used by automatic review." },
                    "issue_number": { "type": "integer" },
                    "issue_url": { "type": "string" },
                    "pr_number": { "type": "integer" },
                    "pr_url": { "type": "string" },
                    "blocked_reason": { "type": "string", "description": "Mark the task blocked, with why." },
                    "unblock": { "type": "boolean", "description": "true clears the blocked mark." },
                    "stage": { "type": "string", "enum": ["backlog", "in_flight", "in_review", "awaiting_approval", "done"], "description": "Move the task to this board column." },
                    "stage_reason": { "type": "string", "description": "Why it moves; recorded with the move." },
                }),
                &["task_id"],
            ),
            example: json!({
                "task_id": "<task_id>",
                "acceptance": ["The file has one row per visible order"],
                "risk": "risky",
                "blocked_reason": "Waiting for the owner to choose the column order."
            }),
        },
        ToolDef {
            name: TASK_RESTART,
            description: "Start a task of your factory over from the base branch, when its \
                          earlier work cannot be continued (a run was refused with \
                          workspace_unrecoverable) or is beyond repair. The task's workspace is \
                          detached and kept with its branch (nothing is deleted; one still \
                          active is archived), the task returns to backlog, and the next \
                          run_spawn for it gets a fresh workspace. Refused while a run on the \
                          task is unsettled (task_has_active_run: stop it first), and with \
                          task_restart_refused while its review round is still open, for a task \
                          that is done, for one the owner approved, for a backlog task with no \
                          workspace, and while its review loop waits on the owner's answer. \
                          Never a way around review findings: those go to a fix round.",
            input_schema: object(
                json!({
                    "task_id": { "type": "string", "description": TASK_ID_DESC },
                    "reason": { "type": "string", "description": "Why the earlier work is abandoned. The owner reads it on the task." },
                }),
                &["task_id", "reason"],
            ),
            example: json!({
                "task_id": "<task_id>",
                "reason": "The branch was deleted, so the earlier work cannot be continued."
            }),
        },
        ToolDef {
            name: RUN_SPAWN,
            description: "Start an implement run for a task with a role from roles. The app \
                          creates the worker's workspace and branch, takes the leases and sends \
                          the brief, then returns the run id at once; it does not wait for the \
                          worker. End your turn after spawning; you are woken when runs settle. \
                          Refused with review_round_cap while the task's review loop waits on \
                          the owner's answer.",
            input_schema: object(
                json!({
                    "task_id": { "type": "string", "description": TASK_ID_DESC },
                    "role_id": { "type": "string", "description": "An implement role id from roles." },
                    "choice_reason": { "type": "string", "description": "Why this role fits the task." },
                    "risks": string_list("Risks the worker must test for."),
                    "decided": string_list("Decisions already made that the worker must not re-argue."),
                }),
                &["task_id", "role_id"],
            ),
            example: json!({
                "task_id": "<task_id>",
                "role_id": "implement-routine",
                "choice_reason": "Routine UI work.",
                "risks": [],
                "decided": ["CSV uses commas, not semicolons."]
            }),
        },
        ToolDef {
            name: RUN_RESUME,
            description: "Start the one fix round for a settled implement or fix run, with the \
                          blocking findings from its review. It continues the worker's own \
                          session when it can. Returns the new run id at once. When the review \
                          role has a loop, the findings come from the loop's ledger: pass none, \
                          or some to narrow them; refused with review_round_cap while the loop \
                          waits on the owner.",
            input_schema: object(
                json!({
                    "run_id": { "type": "string", "description": "The implement or fix run to continue." },
                    "blocking_findings": {
                        "type": "array",
                        "description": "The blocking findings to fix, from the review reports. With a review loop, leave out to send the ledger's open findings, or pass some of them to narrow the list.",
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": { "type": "string" },
                                "line": { "type": "integer", "description": "Leave out when the finding has no line." },
                                "scenario": { "type": "string" },
                                "fix": { "type": "string" },
                                "priority": { "type": "string", "enum": ["P0", "P1", "P2", "P3"], "description": "The finding's priority in the review report, when it has one." },
                                "category": { "type": "string", "description": "The finding's category in the review report, when it has one." },
                                "raisedBy": { "type": "array", "items": { "type": "string" }, "description": "From a merged review: the reviewers that raised it." },
                                "sources": { "type": "array", "items": { "type": "string" }, "description": "From a merged review: the reviewer finding ids it stands for." }
                            },
                            "required": ["path", "scenario", "fix"]
                        }
                    },
                    "note": { "type": "string", "description": "Anything else the worker should know." },
                }),
                &["run_id"],
            ),
            example: json!({
                "run_id": "<run_id>",
                "blocking_findings": [{
                    "path": "src/orders/export.rs",
                    "line": 18,
                    "scenario": "An order with a comma in its name splits into two columns.",
                    "fix": "Quote fields that contain commas."
                }],
                "note": "Only this finding is blocking."
            }),
        },
        ToolDef {
            name: RUN_STOP,
            description: "Stop a worker or reviewer run of your factory: it settles as stopped \
                          and its agent is stopped. Your own run ends only with the factory.",
            input_schema: object(
                json!({
                    "run_id": { "type": "string", "description": RUN_ID_DESC },
                    "reason": { "type": "string", "description": "Why it is stopped." },
                }),
                &["run_id"],
            ),
            example: json!({ "run_id": "<run_id>", "reason": "Superseded by a smaller task." }),
        },
        ToolDef {
            name: RUN_PENDING_REQUESTS,
            description: "List pending questions, plan approvals, or tool/command approval \
                          requests raised by active subagent runs in your factory. Omit run_id \
                          to list across all active subagents, or pass one subagent run_id to \
                          inspect its prompts before answering with run_respond.",
            input_schema: object(
                json!({
                    "run_id": { "type": "string", "description": "Optional subagent run id to filter to." },
                }),
                &[],
            ),
            example: json!({ "run_id": "<run_id>" }),
        },
        ToolDef {
            name: RUN_RESPOND,
            description: "Answer a pending question, plan, or approval request from a subagent \
                          run in your factory. Pass `answers` (keyed by question text) for a \
                          question, or `approved` (true/false) for a plan or approval, with an \
                          optional `note` for feedback or rationale. Review and merge-review \
                          runs are read-only: approving their permission/plan/command prompts \
                          is refused with review_permission_ceiling; answer their questions or \
                          deny with guidance instead. A few approvals are the owner's alone \
                          (pushing or merging without the standing permission, force-pushing or \
                          pushing a protected branch, deleting or writing outside the worktree, \
                          sudo, reading credentials, wider grants): approving one is refused \
                          with owner_only_approval and it goes to the owner, so do not retry; \
                          deny with guidance or leave it.",
            input_schema: object(
                json!({
                    "run_id": { "type": "string", "description": "Subagent run id from factory_status or run_pending_requests." },
                    "request_id": { "type": "string", "description": "The request_id (tool_use_id) from run_pending_requests or your wake line." },
                    "answers": {
                        "type": "object",
                        "description": "Answers keyed by question text (for question prompts)."
                    },
                    "approved": { "type": "boolean", "description": "true to approve or false to deny (for plan or approval prompts)." },
                    "note": { "type": "string", "description": "Optional feedback when denying/suggesting changes, or rationale recorded in the factory log." },
                }),
                &["run_id", "request_id"],
            ),
            example: json!({
                "run_id": "<run_id>",
                "request_id": "req-1",
                "answers": { "Cursor or offset pagination?": "Cursor pagination" },
                "note": "Matches the existing orders API."
            }),
        },
        ToolDef {
            name: REVIEW_SPAWN,
            description: "Start the review of a task's change with a review role (the recipe's \
                          first review role when role_id is left out). Returns the reviewer run \
                          ids at once. Name the risks to examine and what is already decided; \
                          do not give your opinion of the change. With a review loop, refused \
                          with review_round_cap once the rounds allowed are used up (also after \
                          the loop converged or was accepted, until the owner requests changes) \
                          or the loop waits on the owner. Whichever review role you name, a \
                          task's rounds stay under the loop they started with.",
            input_schema: object(
                json!({
                    "task_id": { "type": "string", "description": TASK_ID_DESC },
                    "role_id": { "type": "string", "description": "A review role id from roles." },
                    "risks": string_list("Risks the reviewers must examine."),
                    "decided": string_list("Decisions the reviewers must not re-argue."),
                }),
                &["task_id"],
            ),
            example: json!({
                "task_id": "<task_id>",
                "risks": ["fields with commas or quotes"],
                "decided": ["CSV uses commas."]
            }),
        },
        ToolDef {
            name: RUN_REPORT,
            description: "Read the validated report a run of your factory submitted, with its \
                          status and error. Never the transcript.",
            input_schema: object(
                json!({ "run_id": { "type": "string", "description": RUN_ID_DESC } }),
                &["run_id"],
            ),
            example: json!({ "run_id": "<run_id>" }),
        },
        ToolDef {
            name: ROLES,
            description: "The roles your factory's recipe offers for run_spawn and review_spawn \
                          (`roles`: who runs each and when to pick it) and the recipe's current \
                          `guidance` on choosing between them.",
            input_schema: object(json!({}), &[]),
            example: json!({}),
        },
        ToolDef {
            name: DECISION_RECORD,
            description: "Record a numbered decision (D1, D2, ...) for your factory, with its \
                          reason. Pass task_id when the decision is about one task, so it shows \
                          on that task. Returns its number.",
            input_schema: object(
                json!({
                    "text": { "type": "string", "description": "The decision." },
                    "reason": { "type": "string", "description": "Why." },
                    "task_id": { "type": "string", "description": "The task this decision is about, if it is about one." },
                }),
                &["text"],
            ),
            example: json!({ "text": "CSV export uses commas.", "reason": "Spreadsheet default." }),
        },
        ToolDef {
            name: OWNER_ACTION_ADD,
            description: "Add something only the owner can do (an approval, a credential, a \
                          manual test) to their list. Make it stand alone and lead with your \
                          recommendation. To ask for a task's approval, pass its task_id: a task \
                          moves to done only after the owner completes such an action and none \
                          for it is open.",
            input_schema: object(
                json!({
                    "text": { "type": "string", "description": "What the owner must do." },
                    "task_id": { "type": "string", "description": "The task this is about; required for an approval request." },
                }),
                &["text"],
            ),
            example: json!({
                "task_id": "<task_id>",
                "text": "Approve the CSV export task: checks pass; I recommend merging."
            }),
        },
        ToolDef {
            name: LESSON_RECORD,
            description: "Record a lesson: something that went wrong in a way a rule could have \
                          prevented, and the rule.",
            input_schema: object(
                json!({ "text": { "type": "string", "description": "The lesson and its rule." } }),
                &["text"],
            ),
            example: json!({ "text": "A chained check ran on a half-merged tree. Merge one branch at a time." }),
        },
        ToolDef {
            name: FACTORY_LINK_PR,
            description: "Link the factory's single integration pull request (in integration_branch \
                          delivery mode) so the board, overview and CLI show it. Pass pr_url, \
                          pr_number, or both; pr_number is extracted from pr_url when omitted.",
            input_schema: object(
                json!({
                    "pr_number": { "type": "integer", "description": "Pull request number (extracted from pr_url when omitted)." },
                    "pr_url": { "type": "string", "description": "Pull request https:// URL." },
                }),
                &[],
            ),
            example: json!({
                "pr_number": 42,
                "pr_url": "https://github.com/org/repo/pull/42"
            }),
        },
        ToolDef {
            name: REPORT_SUBMIT,
            description: "Submit your run's report, once, when you are done. Pass the report \
                          JSON in `report`, in the shape your brief shows (a worker report for \
                          implement and fix runs, a reviewer report for reviews). An invalid \
                          report is refused with the reason and your run stays open, so fix it \
                          and call again. After it is accepted, stop.",
            input_schema: object(
                json!({
                    "report": { "type": "object", "description": "The report JSON your brief shows." }
                }),
                &["report"],
            ),
            example: json!({ "report": worker_report_example() }),
        },
    ]
}

/// A second documented example for `report_submit`: a reviewer's report.
pub fn reviewer_report_submit_example() -> Value {
    json!({ "report": reviewer_report_example() })
}

/// The `tools/list` entries a caller may use right now. What a session is
/// shown is [`super::listing`], which also lists `report_submit` to a
/// session between runs.
pub fn tools_for(caller: &Caller) -> Vec<Value> {
    let names: &[&str] = match caller {
        Caller::Lead(_) => LEAD_TOOLS,
        Caller::Run(_) => RUN_TOOLS,
        Caller::Other => &[],
    };
    entries(names)
}

/// The `tools/list` entries for `names`, in definition order.
pub(super) fn entries(names: &[&str]) -> Vec<Value> {
    definitions()
        .iter()
        .filter(|d| names.contains(&d.name))
        .map(ToolDef::listing)
        .collect()
}
