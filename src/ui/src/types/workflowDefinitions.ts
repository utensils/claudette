// Mirrors `src/workflow/format.rs`, `src/workflow/error.rs`, and `src/workflow/catalog.rs`.
import type { TaskStage } from "./factory";
import type { LuaWorkflowSummary } from "../services/tauri/appChat";

export const WORKFLOW_FORMAT_VERSION = 1;
export const ASK_OWNER_TARGET = "ask_owner";

export type WorkflowAccess = "read" | "write";
export type WorkflowReport = "findings" | "worker" | "plan" | "text";
export type WorkflowWait = "all";
export type WorkflowCombine = "findings";

export interface FailurePolicy {
  retry: number;
  then: string;
}

export interface WorkflowDefaults {
  failed: FailurePolicy;
}

export type WorkflowOutcomes = Record<string, string>;

export interface AgentsWorkflowStep {
  type: "agents";
  title?: string | null;
  stage: TaskStage;
  use?: string[];
  choose?: string | null;
  access?: WorkflowAccess;
  report?: WorkflowReport | null;
  wait?: WorkflowWait;
  combine?: WorkflowCombine | null;
  session?: string | null;
  max_rounds?: number | null;
  exhausted?: string | null;
  on: WorkflowOutcomes;
}

export interface GateWorkflowStep {
  type: "gate";
  title?: string | null;
  stage: TaskStage;
  requires?: string[] | null;
  on: WorkflowOutcomes;
}

export interface CommandWorkflowStep {
  type: "command";
  title?: string | null;
  stage: TaskStage;
  run: string[];
  needs_approval?: boolean;
  timeout_minutes?: number | null;
  on: WorkflowOutcomes;
}

export interface ScmWorkflowStep {
  type: "scm";
  title?: string | null;
  stage: TaskStage;
  action: string;
  needs_approval?: boolean;
  on: WorkflowOutcomes;
}

export interface EndWorkflowStep {
  type: "end";
  title?: string | null;
  stage: TaskStage;
}

export type WorkflowStep =
  | AgentsWorkflowStep
  | GateWorkflowStep
  | CommandWorkflowStep
  | ScmWorkflowStep
  | EndWorkflowStep;

export interface WorkflowDefinition {
  version: number;
  id: string;
  /** Left out, not empty, when there is none. `utils/readableName` has what to show then. */
  title?: string | null;
  description?: string | null;
  start: string;
  defaults: WorkflowDefaults;
  steps: Record<string, WorkflowStep>;
}

export type WorkflowDefinitionError = {
  code: string;
  message?: string;
  step?: string;
  outcome?: string;
  target?: string;
  found?: string;
  start?: string;
  steps?: string[];
  agents?: string[];
  agent?: string;
  choose?: string;
  session?: string;
  gate?: string;
  field?: string;
  value?: number;
  min?: number;
  max?: number;
  requires?: string;
  problem?: "blank" | "too_long" | "not_plain";
};

export type WorkflowSource = "app" | "builtin" | "repository";

export interface ListedWorkflow {
  source: WorkflowSource;
  id: string;
  definition: WorkflowDefinition | null;
  raw_json: string | null;
  issues: WorkflowDefinitionError[];
  shadowed_by: WorkflowSource | null;
  origin_path: string | null;
  /** Names the stored version of an app workflow, to pass back when saving over it. */
  revision?: string | null;
  /** Names the version listed here, of any source: what the owner saw when they start or copy it. */
  shown_revision?: string | null;
  /** Whether its commands may run. Only for one that can be used. */
  command_approval?: CommandApprovalStatus;
}

/** What a new workflow began as. Commands nobody approved stay so in a copy. */
export type WorkflowStartedFrom =
  | { kind: "blank" }
  | { kind: "copy"; source: WorkflowSource; id: string; shown_revision: string | null };

export type CommandApprovalStatus = "not_needed" | "needed" | "outdated" | "approved";

export interface WorkflowStepCommand {
  step: string;
  title: string | null;
  /** Program and arguments. */
  run: string[];
  /** Whether the run asks before this step. */
  needs_approval: boolean;
}

/** The commands a workflow runs, and whether the owner wrote or approved exactly these. */
export interface CommandApproval {
  status: CommandApprovalStatus;
  commands: WorkflowStepCommand[];
  /** Names exactly these commands, to pass back when approving them. */
  fingerprint: string;
}

export interface RepoLuaWorkflowInfo {
  origin: string;
  path: string | null;
  source: string;
  summary: LuaWorkflowSummary | null;
  error: string | null;
}

export interface WorkflowList {
  workflows: ListedWorkflow[];
  repository_problem: string | null;
  repository_lua_workflow: RepoLuaWorkflowInfo | null;
}
