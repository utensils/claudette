// Mirrors `src/model/workflow.rs` and the run commands in
// `src-tauri/src/commands/workflow/mod.rs`.
import type { Bot, BotSource } from "./bots";
import type { RecipeAgent } from "./factory";
import type {
  CommandApproval,
  WorkflowDefinition,
  WorkflowSource,
} from "./workflowDefinitions";

export type WorkflowRunStatus =
  | "pending"
  | "running"
  | "needs_owner"
  | "done"
  | "stopped"
  | "failed";

export type WorkflowAgentStatus = "pending" | "running" | "finished" | "failed" | "cancelled";

/** The bot as it was when its run was created. */
export interface BotCopy {
  bot: Bot;
  source: BotSource;
  agent: RecipeAgent;
  instructions: string;
}

/** One try of one agent. */
export interface WorkflowRunAgent {
  run_id: string;
  action_id: string;
  step: string;
  visit: number;
  round: number;
  attempt: number;
  /** The bot's handle. */
  bot: string;
  /** A `BotCopy`; null or anything else when it was stored damaged. */
  bot_config: BotCopy | null;
  chat_session_id: string | null;
  commit: string | null;
  result_commit: string | null;
  status: WorkflowAgentStatus;
  deadline: string | null;
  outcome: string | null;
  /** Its shape follows the bot's `answer_format`. */
  report: unknown;
  error: string | null;
  created_at: string;
  started_at: string | null;
  finished_at: string | null;
}

export interface WorkflowRunDetail {
  id: string;
  workspace_id: string;
  origin_kind: "chat_session";
  origin_session_id: string | null;
  origin_message_id: string | null;
  message: string | null;
  quote: string | null;
  status: WorkflowRunStatus;
  /** What an editing bot waits for: `chat:<session>`, `remote_control:<session>`
   *  or `bot:<session>`. */
  waiting_for: string | null;
  end_reason: string | null;
  error: string | null;
  created_at: string;
  updated_at: string;
  ended_at: string | null;
  agents: WorkflowRunAgent[];
  /** What the run asks the owner. */
  question: WorkflowRunQuestion | null;
  /** Set once every reviewer of the step answered about the same commit. */
  combined: CombinedReview | null;
  /** The plugin's choice the newest agents come from, when a plugin chose them. */
  choice: WorkflowRunChoice | null;
  /** What the owner answered so far. */
  answers: WorkflowRunAnswer[];
  /** Null for bots called from a chat, which then also have no steps. */
  workflow: RunWorkflow | null;
  /** The step at work, the gate, or the step the run asks about. Null once it
   *  is over. */
  current_step: string | null;
  /** Whether the owner is certain to be asked before the run gets to a source
   *  control step, from where it is now. False when it may get there without
   *  asking, such as while an approval stands for the commit. Null when it
   *  cannot get to one, or is over. */
  asks_before_push: boolean | null;
  /** Every step of the definition, also those not reached. Empty, as is
   *  `history`, if the run's events do not add up. */
  steps: WorkflowStepState[];
  /** Every time the run was at a step, oldest first. */
  history: WorkflowStepVisit[];
  /** The last pull request the run opened, or found open at its commit. How far
   *  one is on its way is in the visit's. */
  pull_request: WorkflowPullRequest | null;
}

/** Mirrors `OpenedPullRequest` in `src/workflow/pull_request.rs`. */
export interface WorkflowPullRequest {
  number: number;
  url: string;
  /** The pushed commit, which it is at. */
  commit: string;
  /** False for one that was open already. */
  created: boolean;
}

/** Mirrors `OwnerAnswer` in `src/model/workflow.rs`. */
export interface WorkflowRunAnswer {
  /** The question's. */
  action_id: string;
  /** The gate, or the step the run asked about. */
  step: string;
  answer: string;
  comment: string | null;
  answered_at: string;
}

/** The workflow as it was when the run began, whatever became of it since. */
export interface RunWorkflow {
  source: WorkflowSource;
  id: string;
  title: string | null;
  /** With the commands the owner gave at the start. */
  definition: WorkflowDefinition;
}

export type WorkflowStepStatus =
  | "not_reached"
  | "running"
  /** It waits for the owner's answer. */
  | "needs_owner"
  | "done"
  /** It failed, or found problems. */
  | "problem"
  /** The commit moved while it was at work, so it began again. */
  | "replaced"
  /** The run ended before the step did. */
  | "stopped";

/** A step of the definition as it stands now. */
export interface WorkflowStepState {
  step: string;
  status: WorkflowStepStatus;
  /** How often it began. 0 when it was not reached. */
  round: number;
  /** For a step with `max_rounds`, as the run counts them: `limit` includes
   *  what the owner allowed beyond it. `round` can be higher than `used`, as a
   *  step that begins again because the commit moved spends none. */
  rounds: { used: number; limit: number } | null;
  /** Its last result, or the owner's last answer at a gate. */
  outcome: string | null;
  commit: string | null;
  started_at: string | null;
  finished_at: string | null;
}

/** One time the run was at a step. */
export interface WorkflowStepVisit {
  /** Matches `WorkflowRunAgent.visit`. Grows, with gaps. */
  visit: number;
  step: string;
  /** `ask_owner`: the run asked the owner how to go on with the step. */
  kind: "step" | "ask_owner";
  /** 1 the first time the step began. */
  round: number;
  status: WorkflowStepStatus;
  /** The result or the owner's answer. */
  outcome: string | null;
  /** Where the run went from here: a step, or `ask_owner`. Null while it is
   *  here, and when it stopped here. Can differ from where the definition
   *  sends the outcome. */
  next: string | null;
  /** False for an approval that did not count, because a result was missing or
   *  nobody knew the commit. The run took the outcome's line only if `counted`
   *  and `next` is where that line goes. */
  counted: boolean;
  commit: string | null;
  started_at: string;
  finished_at: string | null;
  /** What went wrong, or why the owner was asked. */
  problem: WorkflowRunProblem | null;
  /** For a gate: what the owner was shown. */
  shown: WorkflowGateShown | null;
  /** What its reviewers found, as `WorkflowRunDetail.combined` but for this
   *  visit. */
  combined: CombinedReview | null;
  /** For a command step that ended. */
  command: WorkflowVisitCommand | null;
  /** For a step that opens a pull request, from its beginning. */
  pull_request: WorkflowVisitPullRequest | null;
}

/** Mirrors `PullRequestShown` in
 *  `src/workflow/executor/detail/pull_request.rs`. */
export interface WorkflowVisitPullRequest {
  /** How far it is, or how far it got: nothing has left this machine, the
   *  commit may be on the remote, it is there, a pull request may be open, or
   *  one is. */
  phase: "preparing" | "pushing" | "pushed" | "creating" | "created";
  /** Where the commit goes. Null before that is known. */
  branch: string | null;
  pull_request: WorkflowPullRequest | null;
  /** Why there is none as the owner approved it. Null while it is at work. */
  problem: WorkflowPullRequestProblem | null;
}

export interface WorkflowPullRequestProblem {
  code: WorkflowPullRequestProblemCode;
  /** The words of git or the provider, in English and without credentials. Show
   *  them as the output of a program: anybody may have written them. */
  text: string;
  /** One may be open all the same: the owner should look before a `retry`. */
  may_be_open: boolean;
}

/** Mirrors `code` in `src/workflow/pull_request.rs`; a later version can have
 *  more. */
export type WorkflowPullRequestProblemCode =
  | "no_remote"
  /** The base branch is on another remote than the branch goes to. */
  | "base_on_other_remote"
  /** The remote has more than one address to push to. */
  | "several_push_urls"
  /** A branch or the remote has a name that git could take for an option. */
  | "invalid_name"
  /** The base branch, or one that is the remote's default. */
  | "protected_branch"
  /** The workspace is on another branch, or on none. */
  | "wrong_branch"
  /** The run goes back to the approval, unless the new commit could not be
   *  read. */
  | "branch_moved"
  | "uncommitted_changes"
  | "remote_unreachable"
  /** The remote or a hook refused it, or it took too long. */
  | "push_failed"
  | "git_failed"
  | "workspace_not_trusted"
  /** The owner's approval does not stand for this commit any more. */
  | "approval_outdated"
  /** The branch on the remote is not where it was pushed to. */
  | "remote_moved"
  | "no_provider"
  /** The plugin lacks an operation that the step needs. */
  | "provider_cannot"
  | "provider_tool_missing"
  /** The provider said no to opening one. */
  | "provider_refused"
  /** The provider could not be asked, so nothing was opened. */
  | "provider_failed"
  | "database_failed"
  /** The answer was lost, and no pull request was found. */
  | "may_be_open"
  /** One is open from this branch, at another commit than the pushed one. */
  | "at_other_commit";

/** What a gate lays before the owner. */
export interface WorkflowGateShown {
  /** The plan nobody worked by yet. */
  plan: string | null;
  /** Every result about the commit of the question. */
  results: WorkflowStepResult[];
  /** The steps whose result about it is missing. While there are any,
   *  `approve` runs them again rather than approving. */
  missing: string[];
}

export interface WorkflowStepResult {
  step: string;
  outcome: string;
  commit: string | null;
  /** The visit it came from. */
  visit: number;
}

/** The end of what a command printed, as plain text. Show it as the output of a
 *  program: anybody may have written it. */
export interface WorkflowCommandOutput {
  text: string;
  /** How many bytes came before it. Above 0 the output is cut. */
  dropped_bytes: number;
}

/** Why nothing can be said about what a command checks. Mirrors `NoResult` in
 *  `src/workflow/command.rs`; a later version can have more codes. */
export type WorkflowCommandNoResult =
  | { code: "not_trusted" }
  | { code: "program_not_found"; program: string }
  /** `error` can be what Nix said. */
  | { code: "could_not_start"; error: string }
  | { code: "signal"; signal: number }
  | { code: "timed_out"; after_seconds: number }
  | { code: "stopped" }
  | { code: "unknown"; error: string }
  /** It ended by itself: `changed_files` of the result has the files. */
  | { code: "changed_files" }
  /** It ended by itself: `changed_branch` of the result has both branches. */
  | { code: "changed_branch" }
  /** The app quit or crashed while it ran, so it may have taken effect. */
  | { code: "interrupted" };

/** The result in a visit, with the last 16 KB of the output. */
export interface WorkflowVisitCommand extends WorkflowCommandResult {
  /** `getWorkflowCommandOutput` has more of it, up to 256 KB. */
  more_output: boolean;
  /** What to ask for it with. */
  action_id: string;
}

/** Mirrors `CommandResult` in `src/workflow/command.rs`. */
export interface WorkflowCommandResult {
  outcome:
    | { type: "passed" }
    | { type: "failed"; exit_code: number }
    | { type: "no_result"; reason: WorkflowCommandNoResult };
  output: WorkflowCommandOutput;
  duration_ms: number;
  /** Something it started could not be stopped. */
  still_running: boolean;
  /** Files git tracks that are not as they were when it began, whatever the
   *  outcome: some of them, and how many. Name them when the run asks. */
  changed_files: { files: string[]; count: number } | null;
  /** It ended on another branch than it began on. Null for no branch. */
  changed_branch: { from: string | null; to: string | null } | null;
}

/** Mirrors `Choice` in `src/workflow/routing.rs`. */
export interface WorkflowRunChoice {
  plugin: string;
  version: string | null;
  /** Handles. */
  bots: string[];
  /** The plugin's own words. */
  reason: string;
  commit: string | null;
}

/** Mirrors `Question` in `src/workflow/executor/detail.rs`. */
export interface WorkflowRunQuestion {
  /** Goes back with the answer. */
  action_id: string;
  answers: string[];
  problem: WorkflowRunProblem | null;
}

/** Why the run asks. `why` can have more values than are named here. */
export interface WorkflowRunProblem {
  step: string;
  why: string;
  /** For `agents_failed`: each bot without an answer, and its reason. */
  agents?: Record<string, string>;
  /** For `choice_failed`: what went wrong, after the plugin's name. For
   *  `action_failed` of a command: `no_result: <code>` (the visit's `command`
   *  says more), `workspace_not_trusted`, `command_changed`, `interrupted` (the
   *  app quit while it ran; it may have taken effect), or
   *  `interrupted: may_still_run`. Of a pull request:
   *  `no_pull_request: <WorkflowPullRequestProblemCode>` (the visit's
   *  `pull_request` says more). */
  reason?: string;
}

/** Mirrors `src/workflow/combine.rs`. Reviewers are named by their handle. */
export interface CombinedReview {
  outcome:
    | "clean"
    | "blocking"
    | "changes_without_findings"
    | "missing_reports"
    | "no_reports";
  findings: CombinedFinding[];
  /** Those that asked for changes without a blocking finding. */
  unexplained: string[];
}

export interface CombinedFinding {
  id: string;
  path: string;
  line: number | null;
  priority: string | null;
  blocking: boolean;
  raised_by: string[];
  raised: RaisedFinding[];
}

export interface RaisedFinding {
  reviewer: string;
  source: string;
  priority: string | null;
  scenario: string;
  fix: string;
}

export interface StartBotRunInput {
  workspace_id: string;
  chat_session_id: string;
  chat_message_id: string | null;
  message: string | null;
  quote: string | null;
  handles: string[];
}

/** What the owner starts a workflow with. Mirrors `StartWorkflow` in
 *  `src/workflow/executor/preflight.rs`. */
export interface StartWorkflowInput {
  workspace_id: string;
  /** The chat the run belongs to. */
  chat_session_id: string;
  chat_message_id: string | null;
  source: WorkflowSource;
  workflow_id: string;
  /** The `shown_revision` of the version the owner saw. */
  shown_revision: string;
  /** What the run is to do. */
  request: string | null;
  quote: string | null;
  /** The owner's own commands, by step, for the steps in
   *  `WorkflowPreflight.check_commands`. */
  commands?: Record<string, string[]>;
}

/** What a preflight looks at: a start, or one in a workspace that is yet to be
 *  made in `repository_id`. That leaves out the checks of the workspace. */
export type PreflightWorkflowInput = Pick<
  StartWorkflowInput,
  "source" | "workflow_id" | "shown_revision" | "commands"
> &
  (
    | { workspace_id: string; chat_session_id?: string | null }
    | { workspace_id?: null; repository_id: string }
  );

/** Mirrors `code` in `src/workflow/executor/preflight.rs`. */
export type WorkflowStartProblemCode =
  | "workspace_not_found"
  | "repository_not_found"
  | "workspace_unavailable"
  /** The owner can allow its code in the app. */
  | "workspace_not_trusted"
  /** Its trust cannot be read or is contradictory: nothing to allow. */
  | "workspace_trust_unknown"
  | "review_workspace"
  | "uncommitted_changes"
  | "changes_unknown"
  | "no_commit"
  | "workflow_run_active"
  | "chat_not_found"
  | "chat_closed"
  | "chat_of_bot"
  | "workflow_not_found"
  | "workflow_id_twice"
  | "workflow_changed"
  | "workflow_invalid"
  | "commands_need_approval"
  | "command_not_replaceable"
  | "command_empty"
  | "step_not_supported"
  | "bot_unknown"
  | "bot_invalid"
  | "bot_needs_approval"
  | "bot_approval_outdated"
  | "bot_approved_gone"
  | "bots_unreadable"
  | "bot_instructions"
  | "bot_agent_unavailable"
  | "bot_cannot_edit"
  | "plugin_missing"
  | "no_bot_to_choose"
  /** These are about the step that opens a pull request. */
  | "no_remote"
  | "base_on_other_remote"
  | "several_push_urls"
  | "protected_branch"
  /** No source control plugin is for the remote, or it is turned off. */
  | "no_provider"
  | "provider_cannot"
  | "provider_tool_missing"
  | "provider_not_signed_in";

/** One reason not to start. */
export interface WorkflowStartProblem {
  code: WorkflowStartProblemCode;
  message: string;
  step: string | null;
  /** The bot's handle, as the step spells it. */
  bot: string | null;
  /** For `workflow_run_active`: the run that is in the way. */
  run: string | null;
}

/** What a start would meet. */
export interface WorkflowPreflight {
  /** Empty when the workflow can start now. */
  problems: WorkflowStartProblem[];
  /** The workflow's commands, to show before approving them. Null when there
   *  is no such workflow, or it is not valid. */
  approval: CommandApproval | null;
  /** The commands the owner may replace at the start. */
  check_commands: WorkflowCheckCommand[];
}

export interface WorkflowCheckCommand {
  step: string;
  title: string | null;
  /** The workflow's own. */
  run: string[];
  /** The owner's last one for this step in this repository. Offer it: it is
   *  not used unless it is sent. */
  remembered: string[] | null;
}

/** A refused start saved nothing. */
export type StartedWorkflow =
  | { result: "started"; run_id: string }
  | ({ result: "refused" } & WorkflowPreflight);

/** A workflow that is not over. */
export interface ActiveWorkflowRun {
  id: string;
  workspace_id: string;
  workspace_name: string;
  repository_id: string;
  /** The workspace sleeps, and the run with it until it is answered. */
  sleeping: boolean;
  chat_session_id: string | null;
  source: WorkflowSource;
  workflow_id: string;
  title: string | null;
  status: WorkflowRunStatus;
  /** As `WorkflowRunDetail.waiting_for`. */
  waiting_for: string | null;
  current_step: string | null;
  current_step_title: string | null;
  created_at: string;
  updated_at: string;
}

/** What the owner is about to do. Sleep ends only a run that is at work. */
export type WorkflowRunEnding =
  | { kind: "sleep"; workspace_id: string }
  | { kind: "archive"; workspace_id: string }
  | { kind: "close_chat"; chat_session_id: string };

/** Who has a workspace now. Nothing else starts there. */
export interface WorkspaceEditor {
  run_id: string;
  /** Only a bot has one. Empty otherwise. */
  session_id: string;
  /** The bot's name, otherwise the step. */
  bot: string;
  /** A bot that edits files, the command of a workflow's step, or a step that
   *  pushes and opens a pull request. */
  kind: "bot" | "command" | "pull_request";
  /** The process of a bot's agent from before Claudette restarted. */
  left?: string;
}

/** The `workspace-turn-changed` event. */
export interface WorkspaceTurnChanged {
  workspace_id: string;
}

/** The `workflow-run-updated` event. */
export interface WorkflowRunUpdated {
  run_id: string;
  /** Null when the run could not be read. */
  workspace_id: string | null;
}
