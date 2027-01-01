import type { Bot, ListedBot } from "../../../types/bots";
import type { ChatSession, Workspace } from "../../../types";
import type { WorkflowRunAgent, WorkflowRunDetail } from "../../../types/workflowRuns";

export const WS = "ws-1";
export const CHAT = "chat-1";
const AT = "2026-12-22T10:00:00.000Z";

export function bot(handle: string, name: string): Bot {
  return {
    format_version: 1,
    handle,
    name,
    picture: null,
    purpose: "",
    instructions: { type: "inline", text: "Look." } as unknown as Bot["instructions"],
    agent: {} as Bot["agent"],
    fallback: [],
    permission: "readonly",
    answer_format: "text",
    timeout_minutes: null,
  };
}

export function listed(handle: string, name: string, over: Partial<ListedBot> = {}): ListedBot {
  return {
    source: "builtin",
    handle,
    bot: bot(handle, name),
    issues: [],
    shadowed_by: null,
    unavailable: null,
    approval: "not_needed",
    access: "readonly",
    fingerprint: null,
    ...over,
  };
}

export function runAgent(handle: string, over: Partial<WorkflowRunAgent> = {}): WorkflowRunAgent {
  return {
    run_id: "run-1",
    action_id: `a-${handle}`,
    step: "bots",
    visit: 1,
    round: 1,
    attempt: 1,
    bot: handle,
    bot_config: null,
    chat_session_id: `tab-${handle}`,
    commit: null,
    result_commit: null,
    status: "running",
    deadline: null,
    outcome: null,
    report: null,
    error: null,
    created_at: AT,
    started_at: AT,
    finished_at: null,
    ...over,
  };
}

export function run(over: Partial<WorkflowRunDetail> = {}): WorkflowRunDetail {
  return {
    id: "run-1",
    workspace_id: WS,
    origin_kind: "chat_session",
    origin_session_id: CHAT,
    origin_message_id: null,
    message: "Is this safe?",
    quote: null,
    status: "running",
    waiting_for: null,
    end_reason: null,
    error: null,
    created_at: AT,
    updated_at: AT,
    ended_at: null,
    agents: [runAgent("reviewer")],
    question: null,
    combined: null,
    choice: null,
    pull_request: null,
    answers: [],
    workflow: null,
    current_step: null,
    asks_before_push: null,
    steps: [],
    history: [],
    ...over,
  };
}

export function session(id: string, over: Partial<ChatSession> = {}): ChatSession {
  return {
    id,
    workspace_id: WS,
    session_id: null,
    name: id,
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: AT,
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
    ...over,
  };
}

export function workspace(over: Partial<Workspace> = {}): Workspace {
  return {
    id: WS,
    repository_id: "repo-1",
    name: "Workspace",
    worktree_path: "/repo",
    branch_name: "main",
    status: "Active",
    status_line: "",
    created_at: AT,
    sort_order: 0,
    remote_connection_id: null,
    agent_status: "Idle",
    input_values: null,
    ...over,
  };
}
