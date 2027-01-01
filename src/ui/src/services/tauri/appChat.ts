import type { QuestionOption } from "../../utils/questionOption";
import { invoke } from "@tauri-apps/api/core";
import type { Recipe, RecipeAgent } from "../../types/factory";

export const APP_CHAT_STATE_UPDATED_EVENT = "app-chat-state-updated";
export const APP_CHAT_DELTA_EVENT = "app-chat-delta";
export const APP_SETTING_CHANGED_EVENT = "app-setting-changed";

export interface AppChatContext {
  active_repository_id: string | null;
  active_workspace_id: string | null;
  active_repository_name: string | null;
  active_workspace_name: string | null;
}

export interface AppChatToolCall {
  tool_use_id: string;
  name: string;
  input: unknown;
  output: string | null;
  is_error: boolean;
  status: "running" | "done" | "error";
}

export interface AppChatMessage {
  id: string;
  role: "user" | "assistant" | "system";
  content: string;
  thinking: string | null;
  tool_calls: AppChatToolCall[];
  created_at: string;
}

export interface AppChatProposedTask {
  title: string;
  spec: string;
  acceptance: string[];
  risk?: "routine" | "risky" | null;
  depends_on: number[];
  hot_files: string[];
}

export interface AppChatFactoryProposal {
  id: string;
  repository_id: string;
  repository_name: string;
  name: string | null;
  goal: string;
  reason: string;
  max_workers: number | null;
  tasks: AppChatProposedTask[];
  recipe_template: string | null;
  workflow_lua: string | null;
  status: "open" | "accepted" | "dismissed";
  factory_id: string | null;
  created_at: string;
}

export type AppChatQuestionOption = QuestionOption;

export interface AppChatQuestionItem {
  question: string;
  header?: string;
  multiSelect?: boolean;
  options: AppChatQuestionOption[];
}

export interface AppChatPendingQuestion {
  tool_use_id: string;
  questions: AppChatQuestionItem[];
  /** Set when an ACP agent asks a permission: only then are an option's id and kind the host's. */
  acp_method?: string;
}

export interface AppChatStateSnapshot {
  messages: AppChatMessage[];
  proposals: AppChatFactoryProposal[];
  status: "idle" | "running" | "needs_attention";
  pending_question: AppChatPendingQuestion | null;
  streaming_text: string;
  streaming_thinking: string;
  active_tool_calls: AppChatToolCall[];
  error: string | null;
}

export interface AcceptAppChatProposalResult {
  proposal_id: string;
  factory_id: string;
  lead_workspace_id: string;
  started: boolean;
}

export interface AppChatDeltaPayload {
  kind: "text" | "thinking";
  delta: string;
}

export interface AppSettingChangedPayload {
  key: string;
  value: string;
}

export interface AppChatSendMessageParams {
  content: string;
  context?: AppChatContext | null;
  backendId?: string | null;
  model?: string | null;
  thinkingEnabled?: boolean;
  effort?: string | null;
}

// ---------------------------------------------------------------------------
// Sandboxed Lua workflow validation & dry-run simulation wire types
// (mirrors `src/factory/lua_workflow.rs`).
// ---------------------------------------------------------------------------

export interface LuaWorkflowSummary {
  hooks: string[];
  has_static_roles: boolean;
  recipe?: Recipe | null;
  /** The script's `guidance`, whether or not it returned `roles`. */
  guidance?: string | null;
  /** Which of `guidance` and `roles` the base recipe has differently, so the script's do nothing. */
  unused?: string[];
}

export interface HookFactoryInfo {
  id?: string;
  name?: string;
  goal?: string;
  delivery_mode?: string;
}

export interface WorkerTaskContext {
  id?: string;
  title?: string;
  spec?: string;
  risk?: string;
  hot_files?: string[];
  stage?: string;
  attempt?: number;
}

export interface WorkerHookContext {
  task?: WorkerTaskContext;
  factory?: HookFactoryInfo;
}

export interface WorkerHookDecision {
  role_id?: string | null;
  model?: string | null;
  backend_id?: string | null;
  effort?: string | null;
  reason?: string | null;
}

export interface ReviewTaskContext {
  id?: string;
  title?: string;
  spec?: string;
  risk?: string;
  hot_files?: string[];
}

export interface ReviewDiffContext {
  files?: string[];
  added_lines?: number;
  removed_lines?: number;
}

export interface ReviewHookContext {
  task?: ReviewTaskContext;
  diff?: ReviewDiffContext;
  round?: number;
  factory?: HookFactoryInfo;
}

export interface ReviewHookDecision {
  role_id?: string | null;
  roles?: string[];
  agents?: RecipeAgent[];
  auto_rounds?: number | null;
  require_owner_approval?: boolean | null;
  reason?: string | null;
}

export interface AfterReviewTaskContext {
  id?: string;
  title?: string;
  risk?: string;
}

export interface AfterReviewFindingsContext {
  p0?: number;
  p1?: number;
  p2?: number;
  blocking?: number;
  total?: number;
}

export interface AfterReviewDiffContext {
  orig_lines?: number;
  fix_lines?: number;
  files?: string[];
}

export interface AfterReviewHookContext {
  task?: AfterReviewTaskContext;
  round?: number;
  auto_rounds?: number;
  verdict?: string;
  findings?: AfterReviewFindingsContext;
  diff?: AfterReviewDiffContext;
}

export type AfterReviewAction = "default" | "approve" | "fix" | "ask_owner";

export interface AfterReviewHookDecision {
  action: AfterReviewAction;
  fix_role_id?: string | null;
  fix_model?: string | null;
  fix_backend_id?: string | null;
  fix_effort?: string | null;
  reason?: string | null;
}

export interface WorkflowSimulationInput {
  name?: string | null;
  select_worker?: WorkerHookContext | null;
  select_review?: ReviewHookContext | null;
  after_review?: AfterReviewHookContext | null;
}

export interface WorkflowSimulationOutput {
  name?: string | null;
  worker_decision?: WorkerHookDecision | null;
  review_decision?: ReviewHookDecision | null;
  after_review_decision?: AfterReviewHookDecision | null;
  warnings?: string[];
}

// ---------------------------------------------------------------------------
// IPC wrappers
// ---------------------------------------------------------------------------

export function appChatGetState(): Promise<AppChatStateSnapshot> {
  return invoke<AppChatStateSnapshot>("app_chat_get_state");
}

export function appChatSendMessage(params: AppChatSendMessageParams): Promise<void> {
  return invoke<void>("app_chat_send_message", {
    content: params.content,
    context: params.context ?? null,
    backendId: params.backendId ?? null,
    model: params.model ?? null,
    thinkingEnabled: params.thinkingEnabled,
    effort: params.effort ?? null,
  });
}

export function appChatStop(): Promise<void> {
  return invoke<void>("app_chat_stop");
}

export function appChatReset(): Promise<void> {
  return invoke<void>("app_chat_reset");
}

export function appChatSubmitAnswer(
  toolUseId: string,
  answers: Record<string, string>,
  optionId?: string,
): Promise<void> {
  return invoke<void>("app_chat_submit_answer", { toolUseId, answers, ...(optionId ? { optionId } : {}) });
}

export function appChatAcceptFactoryProposal(
  proposalId: string,
  startImmediately?: boolean,
): Promise<AcceptAppChatProposalResult> {
  return invoke<AcceptAppChatProposalResult>("app_chat_accept_factory_proposal", {
    proposalId,
    startImmediately,
  });
}

export function appChatDismissFactoryProposal(proposalId: string): Promise<void> {
  return invoke<void>("app_chat_dismiss_factory_proposal", { proposalId });
}

export function validateLuaWorkflow(
  source: string,
  baseRecipe?: Recipe | null,
): Promise<LuaWorkflowSummary> {
  return invoke<LuaWorkflowSummary>("validate_lua_workflow", { source, baseRecipe });
}

export function simulateLuaWorkflow(
  source: string,
  inputs: WorkflowSimulationInput[],
  baseRecipe?: Recipe | null,
): Promise<WorkflowSimulationOutput[]> {
  return invoke<WorkflowSimulationOutput[]>("simulate_lua_workflow", {
    source,
    baseRecipe,
    inputs,
  });
}
