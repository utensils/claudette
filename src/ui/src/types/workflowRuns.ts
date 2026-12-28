// Mirrors `src/model/workflow.rs` and the run commands in
// `src-tauri/src/commands/workflow/mod.rs`.
import type { Bot, BotSource } from "./bots";
import type { RecipeAgent } from "./factory";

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
  /** For `choice_failed`: what went wrong, after the plugin's name. */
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

/** The bot that edits files in a workspace now. Nothing else starts there. */
export interface WorkspaceEditor {
  run_id: string;
  session_id: string;
  /** Its name. */
  bot: string;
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
