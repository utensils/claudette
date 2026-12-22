import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { useAppStore } from "../stores/useAppStore";
import {
  findToolActivity,
  findToolActivityWhere,
} from "../stores/findToolActivity";
import { noteAgentTaskEvent, pruneForegroundAgentTasks } from "../utils/liveAgentTasks";
import { collectInFlightWorkflows } from "../stores/inFlightWorkflows";
import {
  FAILED_BACKGROUND_TASK_STATUS,
  isTerminalBackgroundTaskStatus,
  REAPED_BACKGROUND_TASK_STATUS,
} from "../types/backgroundTaskStatus";
import { reconcileAgentStatesOnTerminal } from "../types/workflow";
import { workflowLaunchTaskId } from "../components/chat/workflowMeta";
import {
  loadChatHistory,
  saveTurnToolActivities,
  updateTurnToolActivityProgress,
  updateTurnAgentActivity,
  setSessionCliInvocation,
} from "../services/tauri";
import type { AgentStreamPayload } from "../types/agent-events";
import type {
  AgentApproval,
  AgentApprovalDetail,
  AgentApprovalKind,
  AgentToolCall,
  ToolActivity,
} from "../stores/useAppStore";
import type { AgentConclusionEvent, ChatMessage } from "../types/chat";
import type { ConversationCheckpoint } from "../types/checkpoint";
import type { TerminalTab } from "../types/terminal";
import { extractToolSummary } from "./toolSummary";
import { parseAskUserQuestion } from "./parseAgentQuestion";
import {
  type BlockToolMap,
  setBlockTool,
  getBlockTool,
  clearBlockToolsForSession,
} from "./blockToolMap";
import { debugChat } from "../utils/chatDebug";
import { StreamDeltaBuffer } from "./streamDeltaBuffer";
import { makeChatMessage } from "../utils/chatMessage";
import { shouldSuppressFactoryUnread } from "../utils/factoryNotifications";
import { extractLatestCallUsage } from "../utils/extractLatestCallUsage";
import { buildCompactionSentinel } from "../utils/compactionSentinel";
import { pickMeterUsageFromResult } from "./pickMeterUsageFromResult";
import { setPlanModeAndPersist } from "../components/chat/planModePersistence";
import { applyAdvisorBlocks, type AdvisorActivityOps } from "./advisorStream";
import {
  createStoreSubagentModelTracker,
  type SubagentModelTracker,
} from "./subagentModelTracking";
import {
  applyCommandLineEvent,
  approvalDetailValue,
  extractAssistantMessageParts,
  firstApprovalDetailString,
  initialToolInputJson,
  isSubagentTranscriptEvent,
  parseAcpApprovalOptions,
} from "./useAgentStreamLogic";
import {
  clearPromptStartTimeIfWorkspaceIdle,
  isRunningBackgroundTask,
  syncWorkspaceTurnStatus,
} from "../components/chat/chatTurnLifecycle";

const ASK_USER_QUESTION_TOOL = "AskUserQuestion";
const CLAUDE_BASH_TOOL = "Bash";
const CODEX_COMMAND_APPROVAL_TOOL = "CodexCommandApproval";
const CODEX_FILE_CHANGE_APPROVAL_TOOL = "CodexFileChangeApproval";
const CODEX_PERMISSIONS_APPROVAL_TOOL = "CodexPermissionsApproval";

/**
 * Resolve every workflow a session's CLI process was still running when it
 * exited.
 *
 * A `Workflow` run lives *inside* the CLI process — nothing can move it
 * forward once that process is gone, and nothing will report on it either.
 * The CLI states the same invariant for its own `background_tasks_changed`
 * level signal: "The level is per-process: nothing is emitted at startup,
 * so consumers must reset to the empty set whenever the session's CLI
 * process (re)starts." `AgentSessionState` holds a single `active_pid` per
 * chat session, so `ProcessExited` is unambiguous — there is no second
 * process that could still own these tasks.
 *
 * On the happy path this reaps nothing: the run's terminal
 * `task_notification` arrived minutes earlier and the activity already
 * reads as finished. It fires on the paths that never produce a
 * notification at all — the user hitting stop, a crash, a session reset —
 * which used to leave `agentStatus` pinned at `"running"` (or unset) with
 * no way out. That wedged the status pill above the composer for the rest
 * of the session, and since the status is persisted, every later reload
 * brought the pill back.
 *
 * Persisted as well as applied in-store. `checkpoint-created` fires before
 * the `result` event, so the row exists by the time we get here; when it
 * doesn't (a stop before any checkpoint) the UPDATE matches nothing, which
 * is exactly right — there is no row to resurrect the pill from.
 *
 * Takes `updateToolActivity` rather than closing over it so it can live at
 * module scope: a helper defined in the hook body would be a new reference
 * every render and would have to be threaded through the stream effect's
 * dependency array, which already lists the store action.
 */
function reapInFlightWorkflows(
  sessionId: string,
  updateToolActivity: (
    sessionId: string,
    toolUseId: string,
    updates: Partial<ToolActivity>,
  ) => void,
): void {
  const state = useAppStore.getState();
  const orphaned = collectInFlightWorkflows(
    state.toolActivities[sessionId] ?? [],
    state.completedTurns[sessionId] ?? [],
  );
  if (orphaned.length === 0) return;
  debugChat("stream", "reap in-flight workflows", {
    sessionId,
    toolUseIds: orphaned.map((a) => a.toolUseId),
  });
  for (const activity of orphaned) {
    // Reconcile the live tree, not just the status. A status-only update
    // leaves the open card counting agents that stopped when the process
    // did — an unfinished fraction behind a run the same write just marked
    // ended, until the next reload disagrees with it.
    const reconciled = activity.workflowProgress?.length
      ? reconcileAgentStatesOnTerminal(
          activity.workflowProgress,
          REAPED_BACKGROUND_TASK_STATUS,
        )
      : null;
    updateToolActivity(sessionId, activity.toolUseId, {
      agentStatus: REAPED_BACKGROUND_TASK_STATUS,
      ...(reconciled ? { workflowProgress: reconciled } : {}),
    });
    // The store's tree is the freshest one anywhere — it holds every
    // `task_progress` tick since the launching turn was checkpointed, which
    // the row does not. Send it when we have one; `null` otherwise, where
    // both columns COALESCE so a status-only write can't blank a good tree.
    void updateTurnToolActivityProgress(
      activity.toolUseId,
      reconciled ? JSON.stringify(reconciled) : null,
      REAPED_BACKGROUND_TASK_STATUS,
      sessionId,
    ).catch((err) => {
      debugChat("stream", "persist reaped workflow status failed", {
        toolUseId: activity.toolUseId,
        error: String(err),
      });
    });
  }
}

/**
 * Resolve a `Workflow` tool call that never launched a background task.
 *
 * The one wedge PR 1023 could not reach. Its machinery all hangs off the
 * terminal `task_notification`, and a `Workflow` call that errors — or
 * returns without starting anything — emits none. The row is checkpointed
 * with no status and an empty tree, `isInFlightWorkflow` reads a missing
 * status as in-flight (correctly, for a run that is genuinely still
 * starting), and the pill sits at `· starting` with no fraction. Nothing
 * clears it but `ProcessExited` — rare, since the CLI process is persistent
 * across turns — or the next boot sweep. In practice: until the app restarts.
 *
 * The `tool_result` is the signal, because it is the *only* thing the run
 * ever emits. `workflowLaunchTaskId` returning null is the positive evidence
 * that there is no task to wait for; a live backgrounded run announces its id
 * here within a second of launch and must be left alone.
 *
 * Deliberately webview-side, and not mirrored in Rust. Rust sees this same
 * tool result, but the activity *row* does not exist yet — the webview writes
 * it via `save_turn_tool_activities` when the turn checkpoints, minutes later
 * — so a Rust-side `finish_workflow_activity` would match zero rows. Marking
 * the live activity terminal instead means the row is *born* terminal, with
 * no second write and no ordering hazard. The usual objection to webview-side
 * resolution ("only works when a webview is listening") does not apply: the
 * row's existence already depends on the webview, so there is no case where
 * Rust could have persisted this and the webview could not.
 */
function resolveNeverStartedWorkflow(
  sessionId: string,
  toolUseId: string,
  resultText: string,
  isError: boolean,
  updateToolActivity: (
    sessionId: string,
    toolUseId: string,
    updates: Partial<ToolActivity>,
  ) => void,
): void {
  const activity = findToolActivity(useAppStore.getState(), sessionId, toolUseId);
  if (activity?.toolName !== "Workflow") return;
  // A run that announced a task id is alive; resolving here would kill every
  // live pill about one second after launch and undo the whole fix.
  if (workflowLaunchTaskId(resultText)) return;
  // Already resolved by some other path — don't overwrite a real outcome.
  if (isTerminalBackgroundTaskStatus(activity.agentStatus)) return;

  const status = isError
    ? FAILED_BACKGROUND_TASK_STATUS
    : REAPED_BACKGROUND_TASK_STATUS;
  debugChat("stream", "resolve never-started workflow", {
    sessionId,
    toolUseId,
    status,
  });
  updateToolActivity(sessionId, toolUseId, { agentStatus: status });
  // Belt-and-braces only. The turn has not checkpointed yet, so this matches
  // no row today — the status reaches disk through the checkpoint write,
  // which copies `agentStatus` onto the row it inserts. The call still covers
  // a replayed result arriving after its turn was already saved.
  void updateTurnToolActivityProgress(toolUseId, null, status, sessionId).catch(
    (err) => {
      debugChat("stream", "persist never-started workflow status failed", {
        toolUseId,
        error: String(err),
      });
    },
  );
}

/**
 * `reapInFlightWorkflows` for subagents: once the session's CLI process has
 * exited, no `SubagentStop` can arrive, so an `Agent` still reading as
 * running (a stopped turn, a crash, a background subagent cut off) would
 * spin forever and replay that way after reload.
 *
 * Deliberately narrow: only an explicit `running` / `starting` status is
 * reaped. Historical Agent rows with a null status (saved before task
 * events were tracked) must not be rewritten as stopped on every exit.
 */
function reapInFlightAgents(
  sessionId: string,
  updateToolActivity: (
    sessionId: string,
    toolUseId: string,
    updates: Partial<ToolActivity>,
  ) => void,
): void {
  const state = useAppStore.getState();
  const candidates = [
    ...(state.toolActivities[sessionId] ?? []),
    ...(state.completedTurns[sessionId] ?? []).flatMap((t) => t.activities),
  ].filter((a) => {
    if (a.toolName !== "Agent") return false;
    const status = (a.agentStatus ?? "").toLowerCase();
    return status === "running" || status === "starting";
  });
  for (const activity of candidates) {
    updateToolActivity(sessionId, activity.toolUseId, {
      agentStatus: REAPED_BACKGROUND_TASK_STATUS,
    });
    persistBackgroundAgentActivity(sessionId, activity.toolUseId);
  }
}

/**
 * Write a background subagent's current state onto its checkpointed row.
 *
 * A no-op while the activity is still in the live lane: the turn's own
 * checkpoint write (`saveTurnToolActivities`) will carry everything. Only
 * once the activity has migrated into `completedTurns` — i.e. the subagent
 * outlived its launching turn — is there a saved row that would otherwise
 * replay a stale "running" status with no result after reload.
 */
function persistBackgroundAgentActivity(
  sessionId: string,
  toolUseId: string,
): void {
  const state = useAppStore.getState();
  const isLive = (state.toolActivities[sessionId] ?? []).some(
    (a) => a.toolUseId === toolUseId,
  );
  if (isLive) return;
  const activity = findToolActivity(state, sessionId, toolUseId);
  if (activity?.toolName !== "Agent") return;
  void updateTurnAgentActivity(sessionId, toolUseId, {
    agentStatus: activity.agentStatus ?? null,
    agentResultText: activity.agentResultText ?? null,
    agentToolCallsJson: activity.agentToolCalls?.length
      ? JSON.stringify(activity.agentToolCalls)
      : null,
    agentThinkingBlocksJson: activity.agentThinkingBlocks?.length
      ? JSON.stringify(activity.agentThinkingBlocks)
      : null,
    agentToolUseCount: activity.agentToolUseCount ?? null,
    agentTotalTokens: activity.agentTotalTokens ?? null,
    agentDurationMs: activity.agentDurationMs ?? null,
    agentModel: activity.agentModel ?? null,
    agentModelSource: activity.agentModelSource ?? null,
    agentContextWindow: activity.agentContextWindow ?? null,
  }).catch((err) => {
    debugChat("stream", "persist background agent failed", {
      toolUseId,
      error: String(err),
    });
  });
}

/** `content_block_delta` stream events — the only ones the delta buffer
 *  absorbs. Everything else flushes it first. */
function isContentDeltaEvent(agentEvent: AgentStreamPayload["event"]): boolean {
  if (!("Stream" in agentEvent)) return false;
  const streamEvent = agentEvent.Stream;
  return (
    "type" in streamEvent &&
    streamEvent.type === "stream_event" &&
    "type" in streamEvent.event &&
    streamEvent.event.type === "content_block_delta"
  );
}

/** Payload of the `agent-permission-prompt` event. */
export interface AgentPermissionPromptPayload {
  child_owned?: boolean;
  workspace_id?: string;
  chat_session_id: string;
  tool_use_id: string;
  tool_name: string;
  input: unknown;
}

/**
 * Show the approval card for a CLI `can_use_tool` request. Driven by the
 * live `agent-permission-prompt` event, and by session snapshots that
 * recover prompts raised while this window wasn't listening (a remote
 * server before connecting, or events lost to a disconnect or lag).
 * `cachedPlanFilePath` is the plan path last seen in the stream, if any.
 */
export function applyAgentPermissionPrompt(
  payload: AgentPermissionPromptPayload,
  cachedPlanFilePath: string | null = null,
): void {
  // Child requests remain independently answerable across parent turns.
  if (payload.child_owned) return;
  const {
    setAgentApproval,
    setAgentQuestion,
    setPlanApproval,
    updateChatSession,
  } = useAppStore.getState();
  const {
    chat_session_id: sessionId,
    tool_use_id: toolUseId,
    tool_name: toolName,
    input,
  } = payload;
  if (toolName === ASK_USER_QUESTION_TOOL) {
    // The CLI guarantees `input` is the validated tool-input object —
    // narrow before handing it to the parser.
    if (input && typeof input === "object") {
      try {
        const questions = parseAskUserQuestion(input as Record<string, unknown>);
        if (questions.length > 0) {
          setAgentQuestion({ sessionId, toolUseId, questions });
          // Keep the ChatSession row in sync so the tab icon + sidebar
          // aggregate reflect the pending attention without a reload.
          updateChatSession(sessionId, {
            needs_attention: true,
            attention_kind: "Ask",
          });
        }
      } catch {
        // Malformed input — ignore (CLI will eventually time out and we
        // auto-deny on session cleanup).
      }
    }
  } else if (toolName === "ExitPlanMode") {
    const inputObj =
      input && typeof input === "object"
        ? (input as Record<string, unknown>)
        : null;
    const codexPlanContent =
      typeof inputObj?.codexPlanContent === "string"
        ? inputObj.codexPlanContent
        : null;
    const isCodexSyntheticPlan =
      inputObj?.codexSyntheticPlan === true && codexPlanContent !== null;
    // Claude's ExitPlanMode tool means the agent is leaving plan mode now.
    // Codex's synthetic plan approval is client-side: keep plan mode on
    // until the user chooses "Approve plan".
    if (!isCodexSyntheticPlan) {
      debugChat("plan-mode", "ExitPlanMode → setPlanMode(false)", { sessionId, origin: "agent-permission-prompt" });
      void setPlanModeAndPersist(sessionId, false);
    }
    let allowedPrompts: Array<{ tool: string; prompt: string }> = [];
    if (inputObj && "allowedPrompts" in inputObj) {
      const ap = inputObj.allowedPrompts;
      if (Array.isArray(ap)) {
        allowedPrompts = ap as Array<{ tool: string; prompt: string }>;
      }
    }
    // Reuse the same plan-file-path discovery the old content_block_stop
    // path used: assistant text, then streaming text, then tool inputs/
    // results, then the cached EnterPlanMode result path.
    const planPathRe = /(\/[^\s)"`]+\/\.claude\/plans\/[^\s)"`]+\.md)/;
    const messages = useAppStore.getState().chatMessages[sessionId] || [];
    let planFilePath: string | null = null;
    for (let i = messages.length - 1; i >= 0; i--) {
      const m = messages[i].content.match(planPathRe);
      if (m) { planFilePath = m[1]; break; }
    }
    if (!planFilePath) {
      const streaming = useAppStore.getState().streamingContent[sessionId] || "";
      const m = streaming.match(planPathRe);
      if (m) planFilePath = m[1];
    }
    if (!planFilePath) {
      const allActivities = useAppStore.getState().toolActivities[sessionId] || [];
      for (const act of allActivities) {
        const m = (act.inputJson + act.resultText).match(planPathRe);
        if (m) { planFilePath = m[1]; break; }
      }
    }
    if (!planFilePath) planFilePath = cachedPlanFilePath;
    setPlanApproval({
      sessionId,
      toolUseId,
      planFilePath,
      allowedPrompts,
      source: isCodexSyntheticPlan ? "codex" : "claude",
      planContent: codexPlanContent,
    });
    updateChatSession(sessionId, {
      needs_attention: true,
      attention_kind: "Plan",
    });
  } else if (toolName === CLAUDE_BASH_TOOL || isCodexApprovalTool(toolName)) {
    if (input && typeof input === "object") {
      const approval = parseCodexApproval(
        sessionId,
        toolUseId,
        toolName,
        input as Record<string, unknown>,
      );
      if (approval) {
        setAgentApproval(approval);
        updateChatSession(sessionId, {
          needs_attention: true,
          attention_kind: "Ask",
        });
      }
    }
  }
}

function isCodexApprovalTool(toolName: string): boolean {
  return (
    toolName === CODEX_COMMAND_APPROVAL_TOOL ||
    toolName === CODEX_FILE_CHANGE_APPROVAL_TOOL ||
    toolName === CODEX_PERMISSIONS_APPROVAL_TOOL
  );
}

function stringField(input: Record<string, unknown>, key: string): string | null {
  const value = input[key];
  if (typeof value !== "string") return null;
  const trimmed = value.trim();
  return trimmed ? trimmed : null;
}

function addDetail(
  details: AgentApproval["details"],
  labelKey: AgentApprovalDetail["labelKey"],
  value: unknown,
) {
  const formatted = approvalDetailValue(value);
  if (formatted) details.push({ labelKey, value: formatted });
}

// Exported only for unit tests — keeps the parsing logic verifiable
// without standing up the full agent stream hook.
export function parseCodexApproval(
  sessionId: string,
  toolUseId: string,
  toolName: string,
  input: Record<string, unknown>,
): AgentApproval | null {
  const kind = stringField(input, "codexApprovalKind") as AgentApprovalKind | null;
  const details: AgentApproval["details"] = [];
  // `codexAgentLabel` is the originating-agent name (e.g. `Pi`). When
  // absent, the approval card falls back to the historical `Codex`
  // wording, preserving the existing Codex experience verbatim.
  const agentLabel = stringField(input, "codexAgentLabel") ?? undefined;
  const securityWarning = stringField(input, "securityWarning") ?? undefined;
  const options = parseAcpApprovalOptions(input.acpOptions);
  const baseApproval = {
    sessionId,
    toolUseId,
    supportsDenyReason: false,
    agentLabel,
    ...(options.length > 0 ? { options } : {}),
    ...(securityWarning ? { securityWarning } : {}),
  };

  // Claude Code only asks about a Bash call when a pull request reviewer
  // wants to post on its own pull request; every other call is settled by the
  // backend. The command is what the user approves, so it is always shown.
  if (toolName === CLAUDE_BASH_TOOL) {
    addDetail(details, "command", input.command);
    if (details.length === 0) return null;
    return {
      ...baseApproval,
      supportsDenyReason: true,
      agentLabel: "Claude",
      kind: "commandExecution",
      details,
    };
  }

  if (toolName === CODEX_COMMAND_APPROVAL_TOOL && kind === "commandExecution") {
    addDetail(details, "command", input.command);
    addDetail(details, "cwd", input.cwd);
    addDetail(details, "reason", input.reason);
    return {
      ...baseApproval,
      kind,
      details,
    };
  }

  if (toolName === CODEX_FILE_CHANGE_APPROVAL_TOOL && kind === "fileChange") {
    addDetail(
      details,
      "path",
      firstApprovalDetailString(input, ["path", "filePath", "grantRoot"]),
    );
    // Pi's sidecar tools (`write`, `edit`) populate these fields on the
    // approval payload. Codex's own file-change approvals leave them
    // undefined, so the `addDetail` helper (which drops empty values)
    // keeps the card visually identical for Codex while finally
    // showing Pi users what they're approving. Order matters here:
    // operation first so the reader knows whether they're looking at a
    // create or an edit before reading the content.
    addDetail(details, "operation", input.operation);
    addDetail(details, "oldText", input.oldText);
    addDetail(details, "newText", input.newText);
    addDetail(details, "reason", input.reason);
    return {
      ...baseApproval,
      kind,
      details,
    };
  }

  if (toolName === CODEX_PERMISSIONS_APPROVAL_TOOL && kind === "permissions") {
    addDetail(details, "cwd", input.cwd);
    addDetail(details, "permissions", input.permissions);
    addDetail(details, "reason", input.reason);
    return {
      ...baseApproval,
      kind,
      details,
    };
  }

  return null;
}

function stringFromUnknown(value: unknown): string | undefined {
  return typeof value === "string" && value.trim() ? value.trim() : undefined;
}

function stringArrayFromUnknown(value: unknown): string[] {
  if (!Array.isArray(value)) return [];
  return value
    .map((item) => (typeof item === "string" ? item.trim() : ""))
    .filter((item) => item.length > 0);
}

interface AgentHookEventPayload {
  workspace_id: string;
  chat_session_id: string;
  input: {
    hook_event_name?: string;
    agent_id?: string;
    agent_type?: string;
    tool_name?: string;
    tool_input?: unknown;
    tool_response?: unknown;
    tool_use_id?: string;
    error?: string;
    last_assistant_message?: unknown;
    claudette_agent_final_result?: unknown;
    claudette_agent_thinking_blocks?: unknown;
  };
}

export function useAgentStream() {
  const setStreamingContent = useAppStore((s) => s.setStreamingContent);
  const setPendingTypewriter = useAppStore((s) => s.setPendingTypewriter);
  const clearStreamingThinking = useAppStore((s) => s.clearStreamingThinking);
  const addChatMessage = useAppStore((s) => s.addChatMessage);
  const addToolActivity = useAppStore((s) => s.addToolActivity);
  const updateToolActivity = useAppStore((s) => s.updateToolActivity);
  const upsertAgentToolCall = useAppStore((s) => s.upsertAgentToolCall);
  const updateWorkspace = useAppStore((s) => s.updateWorkspace);
  const updateChatSession = useAppStore((s) => s.updateChatSession);
  const setAgentQuestion = useAppStore((s) => s.setAgentQuestion);
  const setPlanApproval = useAppStore((s) => s.setPlanApproval);
  const finalizeTurn = useAppStore((s) => s.finalizeTurn);
  const addCompactionEvent = useAppStore((s) => s.addCompactionEvent);

  // Frame-coalesced text / thinking / tool-input deltas. Flushed before every
  // non-delta event (see `StreamDeltaBuffer` for the ordering contract).
  const deltaBufferRef = useRef<StreamDeltaBuffer | null>(null);
  deltaBufferRef.current ??= new StreamDeltaBuffer({
    appendText: (sessionId, text) =>
      useAppStore.getState().appendStreamingContent(sessionId, text),
    appendThinking: (sessionId, text) =>
      useAppStore.getState().appendStreamingThinking(sessionId, text),
    appendToolInput: (sessionId, toolUseId, json) =>
      useAppStore.getState().appendToolActivityInput(sessionId, toolUseId, json),
  });
  const deltaBuffer = deltaBufferRef.current;

  // Subagent model attribution (requested model, observed model, context
  // window); see `subagentModelTracking.ts`.
  const subagentModelsRef = useRef<SubagentModelTracker | null>(null);
  subagentModelsRef.current ??= createStoreSubagentModelTracker(
    persistBackgroundAgentActivity,
  );
  const subagentModels = subagentModelsRef.current;

  // Per-session map: sessionId → (content-block index → tool entry). Two
  // concurrent sessions routinely reuse the same Anthropic content-block
  // indices, so a flat per-index map would let one session's tool ids
  // clobber the other's. Cleared on each session's ProcessExited (only
  // that session's slot — the rest stays intact).
  const blockToolMapRef = useRef<BlockToolMap>({});
  // Per-session turn-state bookkeeping (keyed by session_id).
  const turnMessageCountRef = useRef<Record<string, number>>({});
  const turnFinalizedRef = useRef<Record<string, boolean>>({});
  const turnCheckpointIdRef = useRef<Record<string, string | undefined>>({});
  const turnSawUsageRef = useRef<Record<string, boolean>>({});
  const planFilePathRef = useRef<Record<string, string>>({});
  const thinkingBlocksRef = useRef<Record<string, Set<number>>>({});
  const pendingAgentToolCallsRef = useRef<Record<string, AgentToolCall[]>>({});

  // Recompute the workspace-level `agent_status` from the current
  // per-session statuses plus active background tasks. Priority:
  //   - `Running` if ANY active session is Running.
  //   - `IdleWithBackground` if no session is Running but at least one
  //     active session has a background task in `starting`/`running`.
  //   - `Idle` otherwise.
  // Used as a sentinel (sidebar busy badges, tray icon, auto-updater
  // gating) — it is not displayed verbatim. Call this whenever a session
  // or background task transitions so the aggregate stays accurate even
  // with concurrent sessions and async task updates.
  const ensurePromptStartTime = (wsId: string) => {
    const state = useAppStore.getState();
    if (state.promptStartTime[wsId] == null) {
      state.setPromptStartTime(wsId, Date.now());
    }
  };

  useEffect(() => {
    // Guard against StrictMode double-mount: the async unlisten() promise
    // can't block React's synchronous remount, so a stale listener may
    // briefly coexist with the new one. This flag prevents the stale
    // listener from processing events.
    let active = true;
    const advisorOps = (sessionId: string): AdvisorActivityOps => ({
      hasActivity: (id) =>
        (useAppStore.getState().toolActivities[sessionId] ?? []).some(
          (a) => a.toolUseId === id,
        ),
      add: (activity) => addToolActivity(sessionId, activity),
      update: (id, updates) => updateToolActivity(sessionId, id, updates),
    });
    const currentAssistantOrdinal = (sessionId: string) =>
      (turnMessageCountRef.current[sessionId] || 0) +
      ((useAppStore.getState().streamingContent[sessionId] || "").trim().length > 0
        ? 1
        : 0);
    const unlisten = listen<AgentStreamPayload>("agent-stream", (event) => {
      if (!active) return;
      const { workspace_id: wsId, chat_session_id: sessionId, event: agentEvent } =
        event.payload;

      // Anything other than a content delta may read (or snapshot) the
      // fields the buffer accumulates, so land them first.
      if (!isContentDeltaEvent(agentEvent)) deltaBuffer.flush();

      if ("ProcessExited" in agentEvent) {
        debugChat("stream", "ProcessExited", {
          wsId,
          sessionId,
          alreadyFinalized: !!turnFinalizedRef.current[sessionId],
          checkpointId: turnCheckpointIdRef.current[sessionId] ?? null,
          pendingMessageCount: turnMessageCountRef.current[sessionId] || 0,
          pendingToolCount: (useAppStore.getState().toolActivities[sessionId] || []).length,
        });
        // Only finalize if the `result` event hasn't already done so.
        const wasFinalized = turnFinalizedRef.current[sessionId];
        if (!wasFinalized) {
          finalizeTurn(
            sessionId,
            turnMessageCountRef.current[sessionId] || 0,
            turnCheckpointIdRef.current[sessionId]
          );
        }
        // After `finalizeTurn`, so the activity sits in exactly one lane
        // (`completedTurns`) and the update has one place to land.
        reapInFlightWorkflows(sessionId, updateToolActivity);
        reapInFlightAgents(sessionId, updateToolActivity);
        useAppStore.getState().clearLiveAgentTasks(sessionId);
        subagentModels.reset(sessionId);
        turnMessageCountRef.current[sessionId] = 0;
        turnFinalizedRef.current[sessionId] = false;
        turnCheckpointIdRef.current[sessionId] = undefined;
        turnSawUsageRef.current[sessionId] = false;
        // Natural completion emits a `result` event (wasFinalized=true) → Idle.
        // User stop or crash has no prior `result` → Stopped.
        updateChatSession(sessionId, { agent_status: wasFinalized ? "Idle" : "Stopped" });
        syncWorkspaceTurnStatus(wsId);
        clearPromptStartTimeIfWorkspaceIdle(wsId);
        setStreamingContent(sessionId, "");
        clearStreamingThinking(sessionId);
        clearBlockToolsForSession(blockToolMapRef.current, sessionId);
        delete thinkingBlocksRef.current[sessionId];
        // NOTE: Do NOT clear agentQuestion here. In --print mode the CLI
        // exits immediately after emitting AskUserQuestion, so ProcessExited
        // fires before the user has a chance to answer. The question is
        // cleared when the user responds (onRespond) or sends a new message.

        // Notification sound + command are handled on the Rust side
        // (in ProcessExited handler) so they work even when the webview
        // is suspended (window hidden / close-to-tray).

        return;
      }

      if (!("Stream" in agentEvent)) return;
      const streamEvent = agentEvent.Stream;
      subagentModels.observe(sessionId, streamEvent);
      // A sub-agent's messages live in its Agent widget, not the main chat.
      if (isSubagentTranscriptEvent(streamEvent)) return;
      ensurePromptStartTime(wsId);

      // Handle different stream event types based on the Rust enum serialization
      if ("type" in streamEvent) {
        switch (streamEvent.type) {
          case "system": {
            if (streamEvent.subtype === "command_line") {
              const store = useAppStore.getState();
              const handled = applyCommandLineEvent(
                streamEvent,
                sessionId,
                {
                  getCurrent: (id) =>
                    store.sessionsByWorkspace[wsId]?.find(
                      (cs) => cs.id === id,
                    )?.cli_invocation ?? null,
                  updateSession: (id, line) =>
                    store.updateChatSession(id, { cli_invocation: line }),
                  persist: setSessionCliInvocation,
                },
              );
              if (handled) break;
            }
            if (
              (streamEvent.subtype === "task_started" ||
                streamEvent.subtype === "task_progress" ||
                streamEvent.subtype === "task_notification") &&
              streamEvent.tool_use_id
            ) {
              const updates: Parameters<typeof updateToolActivity>[2] = {
                agentLastEventAt: new Date().toISOString(),
              };
              if (streamEvent.task_id) updates.agentTaskId = streamEvent.task_id;
              if (streamEvent.description || streamEvent.summary) {
                updates.agentDescription =
                  streamEvent.description ?? streamEvent.summary ?? null;
              }
              if (streamEvent.last_tool_name) {
                updates.agentLastToolName = streamEvent.last_tool_name;
              }
              if (typeof streamEvent.usage?.tool_uses === "number") {
                updates.agentToolUseCount = streamEvent.usage.tool_uses;
              }
              if (typeof streamEvent.usage?.total_tokens === "number") {
                updates.agentTotalTokens = streamEvent.usage.total_tokens;
              }
              if (typeof streamEvent.usage?.duration_ms === "number") {
                updates.agentDurationMs = streamEvent.usage.duration_ms;
              }
              // Full replacement snapshot of a Workflow run's phase/agent
              // tree. The CLI only attaches it on real state transitions;
              // the throttled in-between ticks omit the key entirely, and
              // that absence means "unchanged". Assigning unconditionally
              // would blank the card every ~10s mid-run, so only touch
              // `workflowProgress` when the key is actually present.
              if (Array.isArray(streamEvent.workflow_progress)) {
                updates.workflowProgress = streamEvent.workflow_progress;
              }
              if (streamEvent.status) {
                updates.agentStatus = streamEvent.status;
              } else if (
                streamEvent.subtype === "task_progress" ||
                streamEvent.subtype === "task_started"
              ) {
                // A quick agent may never send progress: starting is running.
                updates.agentStatus = "running";
              }
              updateToolActivity(sessionId, streamEvent.tool_use_id, updates);
              noteAgentTaskEvent(
                useAppStore.getState(),
                sessionId,
                streamEvent.tool_use_id,
                streamEvent.subtype,
                updates.agentStatus,
              );
              // A backgrounded Workflow usually finishes after the turn
              // that launched it has already been checkpointed, so its
              // final tree has nowhere to land — `save_turn_tool_activities`
              // ran minutes ago, writing `"[]"` and a null status because
              // the tool_result ("launched in background") arrives within a
              // second of launch, before any progress exists. Write the
              // finished state directly at the activity row instead.
              //
              // Read the tree back out of the store rather than off this
              // event: the CLI attaches `workflow_progress` to `task_progress`
              // ONLY — its `task_notification` payload carries just
              // `task_id` / `tool_use_id` / `status` / `output_file` /
              // `summary` / `usage`, with no tree on any code path. Gating
              // this write on the event carrying one therefore never fired,
              // leaving every finished run to replay as "Starting workflow…"
              // behind a status pill that spun forever.
              //
              // The store is the right source: `updateToolActivity` above has
              // already applied the terminal status, and the last
              // `task_progress` tick left the completed tree there. By now
              // the activity has migrated into `completedTurns`, so the
              // lookup has to check both places — hence `findToolActivity`.
              //
              // Still only on the terminal notification, not on every tick:
              // one write per run instead of dozens, and the completed state
              // is what replay actually needs.
              if (streamEvent.subtype === "task_notification") {
                const activity = findToolActivity(
                  useAppStore.getState(),
                  sessionId,
                  streamEvent.tool_use_id,
                );
                if (activity?.toolName === "Agent") {
                  persistBackgroundAgentActivity(
                    sessionId,
                    streamEvent.tool_use_id,
                  );
                }
                // Persist for workflows even when no tree was ever reported
                // (a run that failed before its first `task_progress`): the
                // terminal status alone still has to land, or the pill keeps
                // spinning. `null` leaves the stored tree untouched in that
                // case rather than blanking it — both columns COALESCE.
                // `agentStatus` is read back off the activity so a
                // notification without an explicit `status` still writes
                // whatever the store settled on.
                if (activity?.toolName === "Workflow") {
                  void updateTurnToolActivityProgress(
                    streamEvent.tool_use_id,
                    // `?.length`, not truthiness: `[]` is truthy in JS, and
                    // the column write is `COALESCE(?1, ...)` — so an empty
                    // tree serializes to `"[]"`, which is not NULL, and
                    // overwrites a good stored tree with an empty one.
                    activity.workflowProgress?.length
                      ? JSON.stringify(activity.workflowProgress)
                      : null,
                    activity.agentStatus ?? null,
                    sessionId,
                  ).catch((err) => {
                    debugChat("stream", "persist workflow progress failed", {
                      toolUseId: streamEvent.tool_use_id,
                      error: String(err),
                    });
                  });
                }
              }
              if (streamEvent.task_id) {
                const pending = pendingAgentToolCallsRef.current[streamEvent.task_id] || [];
                const remaining = pending.filter(
                  (call) => !upsertAgentToolCall(sessionId, streamEvent.task_id!, call),
                );
                if (remaining.length > 0) {
                  pendingAgentToolCallsRef.current[streamEvent.task_id] = remaining;
                } else {
                  delete pendingAgentToolCallsRef.current[streamEvent.task_id];
                }
              }
            }
            // Compaction lifecycle: status -> "compacting" marks start;
            // compact_boundary marks success-path end. `status: "running"`
            // is the abort-path counterpart — emitted by the agent runtime
            // when an auto-compaction failed mid-turn, where there's no
            // boundary divider to clear the Compacting affordance.
            if (
              streamEvent.subtype === "status" &&
              streamEvent.status === "compacting"
            ) {
              updateWorkspace(wsId, { agent_status: "Compacting" });
              break;
            }
            if (
              streamEvent.subtype === "status" &&
              streamEvent.status === "running"
            ) {
              updateWorkspace(wsId, { agent_status: "Running" });
              break;
            }
            if (
              streamEvent.subtype === "compact_boundary" &&
              streamEvent.compact_metadata
            ) {
              const m = streamEvent.compact_metadata;
              const store = useAppStore.getState();
              const afterMessageIndex = (store.chatMessages[sessionId] ?? []).length;

              addCompactionEvent(sessionId, {
                timestamp: new Date().toISOString(),
                trigger: m.trigger,
                preTokens: m.pre_tokens,
                postTokens: m.post_tokens,
                durationMs: m.duration_ms,
                afterMessageIndex,
              });

              // The Tauri bridge persists a COMPACTION sentinel
              // ChatMessage to the DB but does NOT emit it as a live
              // stream event. Synthesize a matching message locally so
              // ChatPanel's sentinel dispatch renders the divider
              // immediately. The DB row uses a different UUID; on
              // workspace reload the DB version replaces this live
              // copy transparently.
              const sentinel = buildCompactionSentinel({
                trigger: m.trigger,
                preTokens: m.pre_tokens,
                postTokens: m.post_tokens,
                durationMs: m.duration_ms,
              });
              const liveSentinel = makeChatMessage({
                workspaceId: wsId,
                sessionId,
                role: "System",
                content: sentinel,
                cacheReadTokens: m.post_tokens,
              });
              store.addChatMessage(sessionId, liveSentinel);

              // Drop the ContextMeter to the post-compaction baseline
              // during the live session. Zeros (not undefined) keep
              // `computeMeterState` from hiding the meter — the CLI has
              // reset the working context, so showing 0+postTokens+0
              // reflects the actual post-compaction state.
              store.setLatestTurnUsage(sessionId, {
                inputTokens: 0,
                outputTokens: 0,
                cacheReadTokens: m.post_tokens,
                cacheCreationTokens: undefined,
              });

              updateWorkspace(wsId, { agent_status: "Running" });
              break;
            }
            if (streamEvent.subtype === "acp_commands_updated") {
              window.dispatchEvent(
                new CustomEvent("claudette:acp-commands-updated", {
                  detail: { sessionId },
                }),
              );
              break;
            }
            if (
              streamEvent.subtype === "acp_mode_changed" &&
              typeof streamEvent.state === "string"
            ) {
              void setPlanModeAndPersist(sessionId, streamEvent.state === "plan");
              break;
            }
            // Other system subtypes (init, hook_*, etc.) — no action.
            break;
          }
          case "stream_event": {
            const inner = streamEvent.event;
            if ("type" in inner) {
              switch (inner.type) {
                case "message_delta": {
                  // Live meter update during streaming. Usage here is
                  // per-assistant-message cumulative — input_tokens reflects
                  // the prompt size for the current API call (grows across
                  // tool-use iterations as context accumulates), and
                  // output_tokens grows as the model generates. The `result`
                  // event later overwrites this with iterations[0] for the
                  // canonical per-call end-of-turn reading; this case just
                  // fills the gap in between so the meter doesn't sit stale.
                  if (inner.usage) {
                    const { setLatestTurnUsage } = useAppStore.getState();
                    turnSawUsageRef.current[sessionId] = true;
                    setLatestTurnUsage(sessionId, {
                      totalTokens: inner.usage.total_tokens ?? undefined,
                      inputTokens: inner.usage.input_tokens,
                      outputTokens: inner.usage.output_tokens,
                      cacheReadTokens:
                        inner.usage.cache_read_input_tokens ?? undefined,
                      cacheCreationTokens:
                        inner.usage.cache_creation_input_tokens ?? undefined,
                      modelContextWindow:
                        inner.usage.model_context_window ?? undefined,
                    });
                  }
                  break;
                }
                case "content_block_delta": {
                  const delta = inner.delta;
                  if ("type" in delta && delta.type === "text_delta") {
                    deltaBuffer.appendText(sessionId, delta.text);
                  }
                  if (
                    "type" in delta &&
                    delta.type === "input_json_delta" &&
                    delta.partial_json
                  ) {
                    const entry = getBlockTool(
                      blockToolMapRef.current,
                      sessionId,
                      inner.index,
                    );
                    if (entry) {
                      deltaBuffer.appendToolInput(
                        sessionId,
                        entry.toolUseId,
                        delta.partial_json,
                      );
                    }
                  }
                  if (
                    "type" in delta &&
                    delta.type === "tool_use_delta" &&
                    delta.partial_json
                  ) {
                    const entry = getBlockTool(
                      blockToolMapRef.current,
                      sessionId,
                      inner.index,
                    );
                    if (entry) {
                      deltaBuffer.appendToolInput(
                        sessionId,
                        entry.toolUseId,
                        delta.partial_json,
                      );
                    }
                  }
                  if (
                    "type" in delta &&
                    delta.type === "thinking_delta" &&
                    "thinking" in delta &&
                    delta.thinking
                  ) {
                    deltaBuffer.appendThinking(sessionId, delta.thinking);
                  }
                  break;
                }
                case "content_block_start": {
                  if (
                    inner.content_block &&
                    "type" in inner.content_block &&
                    inner.content_block.type === "thinking"
                  ) {
                    (thinkingBlocksRef.current[sessionId] ??= new Set()).add(inner.index);
                    // Clear previous thinking — new turn's thinking replaces old.
                    clearStreamingThinking(sessionId);
                  }
                  if (
                    inner.content_block &&
                    "type" in inner.content_block &&
                    inner.content_block.type === "tool_use"
                  ) {
                    const inputJson = initialToolInputJson(
                      inner.content_block.input,
                    );
                    setBlockTool(
                      blockToolMapRef.current,
                      sessionId,
                      inner.index,
                      {
                        toolUseId: inner.content_block.id,
                        toolName: inner.content_block.name,
                      },
                    );
                    addToolActivity(sessionId, {
                      toolUseId: inner.content_block.id,
                      toolName: inner.content_block.name,
                      inputJson,
                      resultText: "",
                      collapsed: true,
                      summary: inputJson
                        ? extractToolSummary(inner.content_block.name, inputJson)
                        : "",
                      startedAt: new Date().toISOString(),
                      assistantMessageOrdinal:
                        (turnMessageCountRef.current[sessionId] || 0) +
                        ((useAppStore.getState().streamingContent[sessionId] || "")
                          .trim().length > 0
                          ? 1
                          : 0),
                    });
                    // Detect plan mode changes from agent tool calls. Persist
                    // alongside the in-memory update so an agent-driven
                    // ExitPlanMode survives a restart instead of being
                    // clobbered by the global `default_plan_mode` on remount.
                    if (inner.content_block.name === "EnterPlanMode") {
                      void setPlanModeAndPersist(sessionId, true);
                    } else if (inner.content_block.name === "ExitPlanMode") {
                      debugChat("plan-mode", "ExitPlanMode → setPlanMode(false)", { sessionId, origin: "content_block_start" });
                      void setPlanModeAndPersist(sessionId, false);
                    }
                  }
                  if (inner.content_block) {
                    applyAdvisorBlocks(
                      [inner.content_block],
                      advisorOps(sessionId),
                      currentAssistantOrdinal(sessionId),
                    );
                  }
                  break;
                }
                case "content_block_stop": {
                  if (thinkingBlocksRef.current[sessionId]?.has(inner.index)) {
                    thinkingBlocksRef.current[sessionId].delete(inner.index);
                    break;
                  }
                  const entry = getBlockTool(
                    blockToolMapRef.current,
                    sessionId,
                    inner.index,
                  );
                  if (!entry) break;

                  // Read accumulated input JSON from the tool activity.
                  const activities =
                    useAppStore.getState().toolActivities[sessionId] || [];
                  const activity = activities.find(
                    (a) => a.toolUseId === entry.toolUseId
                  );

                  // Extract a one-line summary from the tool input.
                  if (activity?.inputJson) {
                    const summary = extractToolSummary(
                      entry.toolName,
                      activity.inputJson
                    );
                    if (summary) {
                      updateToolActivity(sessionId, entry.toolUseId, { summary });
                    }
                  }

                  // AskUserQuestion / ExitPlanMode card-showing is NOT driven
                  // by content_block_stop. The Rust bridge emits an
                  // `agent-permission-prompt` event the moment the CLI's
                  // `control_request` is captured (and pending_permissions is
                  // populated). The listener below handles those tools — that
                  // way the card cannot be clicked before the Rust side is
                  // ready to receive the answer, and a card never gets
                  // re-shown after the user has already answered it.
                  break;
                }
              }
            }
            break;
          }
          case "assistant": {
            // Full message received — it's already persisted by the backend.
            // The CLI may fire multiple assistant events per turn: one with
            // thinking blocks only (no text), then one with text. We only
            // add a message and clear thinking when we have actual text.
            applyAdvisorBlocks(
              streamEvent.message.content,
              advisorOps(sessionId),
              currentAssistantOrdinal(sessionId),
            );
            const { text, thinking } = extractAssistantMessageParts(
              streamEvent.message.content,
            );
            if (text) {
              turnMessageCountRef.current[sessionId] =
                (turnMessageCountRef.current[sessionId] || 0) + 1;
              debugChat("stream", "assistant", {
                sessionId,
                textLength: text.length,
                turnMessageCount: turnMessageCountRef.current[sessionId],
              });
              const messageId = crypto.randomUUID();
              // Latch the final text for the typewriter so StreamingMessage
              // can keep draining after streamingContent clears. The matching
              // messageId tells MessagesWithTurns to hide the just-added
              // completed message until drain finishes.
              setPendingTypewriter(sessionId, messageId, text);
              addChatMessage(
                sessionId,
                makeChatMessage({
                  id: messageId,
                  workspaceId: wsId,
                  sessionId,
                  role: "Assistant",
                  content: text,
                  thinking:
                    useAppStore.getState().streamingThinking[sessionId] ||
                    thinking ||
                    null,
                }),
              );
              // streamingThinking is NOT cleared here — StreamingThinkingBlock
              // needs to keep rendering through the typewriter drain so the
              // block doesn't vanish between streamingContent clearing and the
              // completed message unhiding. It's cleared atomically with
              // pendingTypewriter at drain-complete via finishTypewriterDrain.
            }
            setStreamingContent(sessionId, "");
            break;
          }
          case "result": {
            debugChat("stream", "result", {
              sessionId,
              checkpointId: turnCheckpointIdRef.current[sessionId] ?? null,
              pendingMessageCount: turnMessageCountRef.current[sessionId] || 0,
              pendingToolCount: (useAppStore.getState().toolActivities[sessionId] || []).length,
            });
            // CompletedTurn / TurnFooter keep aggregate semantics — the
            // top-level `result.usage.*` is the total cost/work across
            // all inner tool-use iterations in this Claudette-level turn.
            finalizeTurn(
              sessionId,
              turnMessageCountRef.current[sessionId] || 0,
              turnCheckpointIdRef.current[sessionId],
              streamEvent.duration_ms,
              streamEvent.usage?.input_tokens,
              streamEvent.usage?.output_tokens,
              streamEvent.usage?.cache_read_input_tokens ?? undefined,
              streamEvent.usage?.cache_creation_input_tokens ?? undefined,
            );
            const meterUsage = pickMeterUsageFromResult(streamEvent);
            const { setLatestTurnUsage, clearLatestTurnUsage } =
              useAppStore.getState();
            if (meterUsage) setLatestTurnUsage(sessionId, meterUsage);
            else if (!turnSawUsageRef.current[sessionId]) clearLatestTurnUsage(sessionId);
            turnMessageCountRef.current[sessionId] = 0;
            turnFinalizedRef.current[sessionId] = true;
            turnSawUsageRef.current[sessionId] = false;
            updateChatSession(sessionId, { agent_status: "Idle" });
            pruneForegroundAgentTasks(useAppStore.getState(), sessionId);
            syncWorkspaceTurnStatus(wsId);
            clearPromptStartTimeIfWorkspaceIdle(wsId);
            const currentState = useAppStore.getState();
            if (
              !shouldSuppressFactoryUnread(
                wsId,
                currentState.factories,
                currentState.tasksByFactory,
                currentState.factorySubagentNotifications,
              )
            ) {
              currentState.markWorkspaceAsUnread(wsId);
            }
            break;
          }
          case "user": {
            // Tool results — update matching tool activities and extract
            // plan file path from EnterPlanMode results.
            const planPathRe = /(\/[^\s)"`]+\/\.claude\/plans\/[^\s)"`]+\.md)/;
            const blocks = Array.isArray(streamEvent.message.content)
              ? streamEvent.message.content
              : [];
            for (const block of blocks) {
              if (block.type === "tool_result") {
                const text =
                  typeof block.content === "string"
                    ? block.content
                    : JSON.stringify(block.content);
                updateToolActivity(sessionId, block.tool_use_id, {
                  resultText: text,
                });
                resolveNeverStartedWorkflow(
                  sessionId,
                  block.tool_use_id,
                  text ?? "",
                  block.is_error === true,
                  updateToolActivity,
                );
                // Capture plan file path from tool results (e.g. EnterPlanMode).
                const pm = text.match(planPathRe);
                if (pm) planFilePathRef.current[sessionId] = pm[1];
              }
            }
            break;
          }
        }
      }
    });

    return () => {
      active = false;
      deltaBuffer.flush();
      unlisten.then((fn) => fn());
    };
  }, [
    deltaBuffer,
    subagentModels,
    setStreamingContent,
    clearStreamingThinking,
    addChatMessage,
    setPendingTypewriter,
    addToolActivity,
    updateToolActivity,
    updateWorkspace,
    setAgentQuestion,
    setPlanApproval,
    upsertAgentToolCall,
    finalizeTurn,
    addCompactionEvent,
    updateChatSession,
  ]);

  useEffect(() => {
    let active = true;
    const unlisten = listen<AgentHookEventPayload>("agent-hook-event", (event) => {
      if (!active) return;
      deltaBuffer.flush();
      const { chat_session_id: sessionId, input } = event.payload;
      const agentId = input.agent_id;
      const hookName = input.hook_event_name;
      if (!agentId || !hookName) return;

      if (hookName === "SubagentStart") {
        const pending = pendingAgentToolCallsRef.current[agentId] || [];
        const remaining = pending.filter((call) => !upsertAgentToolCall(sessionId, agentId, call));
        if (remaining.length > 0) {
          pendingAgentToolCallsRef.current[agentId] = remaining;
        } else {
          delete pendingAgentToolCallsRef.current[agentId];
        }
        return;
      }

      if (hookName === "SubagentStop") {
        // Search completed turns too: a `run_in_background` subagent stops
        // long after the turn that launched it was finalized, and a
        // live-only lookup dropped its result and left it "running".
        const activity = findToolActivityWhere(
          useAppStore.getState(),
          sessionId,
          (item) =>
            item.agentTaskId === agentId ||
            item.toolUseId === input.tool_use_id ||
            item.toolUseId === agentId,
        );
        if (!activity) return;
        const finalResult =
          stringFromUnknown(input.last_assistant_message) ??
          stringFromUnknown(input.claudette_agent_final_result);
        const thinkingBlocks = stringArrayFromUnknown(
          input.claudette_agent_thinking_blocks,
        );
        const updates: Parameters<typeof updateToolActivity>[2] = {
          agentStatus: input.error ? "failed" : "completed",
        };
        if (finalResult) updates.agentResultText = finalResult;
        if (thinkingBlocks.length > 0) {
          updates.agentThinkingBlocks = thinkingBlocks;
        }
        updateToolActivity(sessionId, activity.toolUseId, updates);
        useAppStore
          .getState()
          .setAgentTaskLive(sessionId, activity.toolUseId, false);
        persistBackgroundAgentActivity(sessionId, activity.toolUseId);
        return;
      }

      if (
        hookName !== "PreToolUse" &&
        hookName !== "PostToolUse" &&
        hookName !== "PostToolUseFailure"
      ) {
        return;
      }

      const toolUseId = input.tool_use_id;
      const toolName = input.tool_name;
      if (!toolUseId || !toolName) return;

      const now = new Date().toISOString();
      const call: AgentToolCall = {
        toolUseId,
        toolName,
        agentId,
        agentType: input.agent_type ?? null,
        input: input.tool_input,
        response: input.tool_response,
        error: input.error ?? null,
        status:
          hookName === "PostToolUseFailure"
            ? "failed"
            : hookName === "PostToolUse"
              ? "completed"
              : "running",
        startedAt: now,
        completedAt: hookName === "PreToolUse" ? null : now,
      };

      if (!upsertAgentToolCall(sessionId, agentId, call)) {
        pendingAgentToolCallsRef.current[agentId] = [
          ...(pendingAgentToolCallsRef.current[agentId] || []).filter(
            (item) => item.toolUseId !== toolUseId,
          ),
          call,
        ];
      }
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [deltaBuffer, upsertAgentToolCall, updateToolActivity]);

  // Listen for `agent-permission-prompt` — emitted by the Rust bridge the
  // moment a CLI `control_request: can_use_tool` is captured for
  // AskUserQuestion / ExitPlanMode and the corresponding pending_permissions
  // entry exists. Driving the card from this event (instead of the much
  // earlier `content_block_stop`) eliminates the race where the user could
  // click before the Rust side was ready to receive the answer.
  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      workspace_id: string;
      chat_session_id: string;
      tool_use_id: string;
      tool_name: string;
      input: unknown;
    }>("agent-permission-prompt", (event) => {
      if (!active) return;
      deltaBuffer.flush();
      applyAgentPermissionPrompt(
        event.payload,
        planFilePathRef.current[event.payload.chat_session_id] ?? null,
      );
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [deltaBuffer]);

  // Listen for checkpoint-created events from the backend.
  const addCheckpoint = useAppStore((s) => s.addCheckpoint);
  const setChatMessages = useAppStore((s) => s.setChatMessages);
  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      workspace_id: string;
      chat_session_id: string;
      checkpoint: ConversationCheckpoint;
    }>("checkpoint-created", (event) => {
      if (!active) return;
      // The turn's tool activities are snapshotted below; their input JSON
      // must be complete.
      deltaBuffer.flush();
      const { chat_session_id: sessionId, checkpoint } = event.payload;
      addCheckpoint(sessionId, checkpoint);
      turnCheckpointIdRef.current[sessionId] = checkpoint.id;

      // Persist tool activities for the just-completed turn, then reload
      // messages so the store has DB-persisted IDs. The save MUST complete
      // before any subsequent loadCompletedTurns() reads, otherwise the DB
      // snapshot will be stale and overwrite the in-memory turns.
      // NOTE: checkpoint-created fires BEFORE the agent-stream result event,
      // so finalizeTurn() hasn't run yet. Read from toolActivities (pre-
      // finalization) and turnMessageCountRef instead of completedTurns.
      const currentActivities = useAppStore.getState().toolActivities[sessionId] || [];
      debugChat("stream", "checkpoint-created", {
        sessionId,
        checkpointId: checkpoint.id,
        checkpointMessageId: checkpoint.message_id,
        turnIndex: checkpoint.turn_index,
        currentToolCount: currentActivities.length,
        pendingMessageCount: turnMessageCountRef.current[sessionId] || 0,
      });
      const savePromise = currentActivities.length > 0
        ? (() => {
            const messageCount = turnMessageCountRef.current[sessionId] || 0;
            const activities = currentActivities.map((a, i) => ({
              id: crypto.randomUUID(),
              checkpoint_id: checkpoint.id,
              tool_use_id: a.toolUseId,
              tool_name: a.toolName,
              input_json: a.inputJson,
              result_text: a.resultText,
              summary: a.summary,
              sort_order: i,
              assistant_message_ordinal: a.assistantMessageOrdinal ?? 0,
              agent_task_id: a.agentTaskId ?? null,
              agent_description: a.agentDescription ?? null,
              agent_last_tool_name: a.agentLastToolName ?? null,
              agent_tool_use_count: a.agentToolUseCount ?? null,
              agent_status: a.agentStatus ?? null,
              agent_tool_calls_json: JSON.stringify(a.agentToolCalls ?? []),
              agent_thinking_blocks_json: JSON.stringify(
                a.agentThinkingBlocks ?? [],
              ),
              agent_result_text: a.agentResultText ?? null,
              workflow_progress_json: JSON.stringify(a.workflowProgress ?? []),
              agent_total_tokens: a.agentTotalTokens ?? null,
              agent_duration_ms: a.agentDurationMs ?? null,
              agent_model: a.agentModel ?? null,
              agent_model_source: a.agentModelSource ?? null,
              agent_context_window: a.agentContextWindow ?? null,
            }));
            return saveTurnToolActivities(checkpoint.id, messageCount, activities);
          })()
        : Promise.resolve();

      // Wait for the save to finish, then reload messages so the store has
      // the persisted message IDs (frontend assigns its own UUIDs during
      // streaming, which won't match checkpoint.message_id).
      savePromise
        .then(() => {
          debugChat("stream", "checkpoint-save-complete", {
            sessionId,
            checkpointId: checkpoint.id,
          });
        })
        .catch((e) => {
          console.error("Failed to save turn tool activities:", e);
          debugChat("stream", "checkpoint-save-failed", {
            sessionId,
            checkpointId: checkpoint.id,
            error: String(e),
          });
        })
        .then(() => loadChatHistory(sessionId))
        .then((msgs) => {
          if (!msgs) return;
          const filtered = msgs.filter(
            (m: ChatMessage) => m.role !== "Assistant" || m.content.trim() !== "" || !!m.thinking,
          );
          debugChat("stream", "checkpoint-reload-chat-history", {
            sessionId,
            checkpointId: checkpoint.id,
            messageCount: filtered.length,
            messageIds: filtered.map((msg) => msg.id),
          });
          setChatMessages(sessionId, filtered);
          const callUsage = extractLatestCallUsage(filtered);
          const { setLatestTurnUsage, clearLatestTurnUsage } =
            useAppStore.getState();
          if (callUsage) setLatestTurnUsage(sessionId, callUsage);
          // Preserve the just-emitted result.usage when the CLI does not also
          // write token metadata onto assistant messages (observed with
          // Claude Code gateway backends). Initial history loads still clear
          // stale meter state when no persisted token data exists.
          else if (!useAppStore.getState().latestTurnUsage[sessionId]) {
            clearLatestTurnUsage(sessionId);
          }
        })
        .catch((e) => console.error("Failed to reload messages after checkpoint:", e));
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [addCheckpoint, deltaBuffer, setChatMessages]);

  // Listen for workspace-renamed events (auto-rename after first prompt).
  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      workspace_id: string;
      name: string;
      branch_name: string;
    }>("workspace-renamed", (event) => {
      if (!active) return;
      const { workspace_id: wsId, name, branch_name } = event.payload;
      updateWorkspace(wsId, { name, branch_name });
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [updateWorkspace]);

  // Listen for session-renamed events. The backend emits this from
  // `try_generate_session_name` after Haiku produces a short label
  // for the first user prompt — the same flow that renames the
  // workspace. Without this listener the chat tab kept its `New chat`
  // placeholder until the user switched workspaces and came back, at
  // which point `SessionTabs`' mount effect re-fetched the session
  // list and the renamed value finally surfaced. Mirroring the
  // workspace-renamed handler closes that gap so the tab updates
  // live.
  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      session_id: string;
      name: string;
    }>("session-renamed", (event) => {
      if (!active) return;
      const { session_id, name } = event.payload;
      updateChatSession(session_id, { name });
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [updateChatSession]);

  // Listen for backend-authored system messages that the chat command
  // inserts into the DB out-of-band (currently: env-provider trust
  // warnings emitted before agent spawn). The DB insert keeps the
  // message in history; this event mirrors it into the live store so
  // the user sees it immediately, not only after the failing turn
  // finalizes and triggers a history reload.
  useEffect(() => {
    let active = true;
    const unlisten = listen<ChatMessage>("chat-system-message", (event) => {
      if (!active) return;
      addChatMessage(event.payload.chat_session_id, event.payload);
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [addChatMessage]);

  // Backend-authored chat messages that are not tied to the normal GUI send
  // path. Claude Remote Control uses this for remote-origin user prompts, and
  // the scheduler uses it to render a fired prompt live. Dedup by id: these
  // rows are also persisted (by the same id), so a reload re-reads them — and
  // if a path ever emits the same message twice, we must not double-render.
  useEffect(() => {
    let active = true;
    const unlisten = listen<ChatMessage>("chat-message", (event) => {
      if (!active) return;
      const { chat_session_id: sessionId, id } = event.payload;
      const existing = useAppStore.getState().chatMessages[sessionId];
      if (existing?.some((m) => m.id === id)) return;
      addChatMessage(sessionId, event.payload);
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [addChatMessage]);

  // Listen for agent-authored attachments delivered via the
  // `mcp__claudette__send_to_user` tool. The Rust bridge has already
  // persisted them; we just need to mirror into the in-memory store so the
  // chat surface re-renders. Reuses the existing user-attachment shape +
  // rendering — origin: "agent" lets future code distinguish if needed.
  const addChatAttachments = useAppStore((s) => s.addChatAttachments);
  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      workspace_id: string;
      chat_session_id: string;
      message_id: string;
      attachment: {
        id: string;
        message_id: string;
        filename: string;
        media_type: string;
        size_bytes: number;
        width: number | null;
        height: number | null;
        tool_use_id: string | null;
        data_base64: string;
        caption?: string | null;
      };
    }>("agent-attachment-created", (event) => {
      if (!active) return;
      // Store keys `chatAttachments` by chat_session_id (a single workspace
      // can have several sessions), so we route by that. workspace_id is
      // present too but unused here.
      const { chat_session_id: sessionId, attachment } = event.payload;
      addChatAttachments(sessionId, [
        {
          id: attachment.id,
          message_id: attachment.message_id,
          filename: attachment.filename,
          media_type: attachment.media_type,
          data_base64: attachment.data_base64,
          text_content: null,
          width: attachment.width,
          height: attachment.height,
          size_bytes: attachment.size_bytes,
          origin: "agent",
          tool_use_id: attachment.tool_use_id,
        },
      ]);
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [addChatAttachments]);

  // Listen for agent-presented conclusions delivered via the
  // `mcp__claudette__present_conclusion` tool. The Rust bridge has already
  // persisted the row; we mirror it into the store so the inline conclusion
  // card renders live. The event payload IS the serialized AgentConclusion.
  const addChatConclusions = useAppStore((s) => s.addChatConclusions);
  useEffect(() => {
    let active = true;
    const unlisten = listen<AgentConclusionEvent>(
      "agent-conclusion-created",
      (event) => {
        if (!active) return;
        const conclusion = event.payload;
        addChatConclusions(conclusion.chat_session_id, [conclusion]);
      },
    );
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, [addChatConclusions]);

  useEffect(() => {
    let active = true;
    const unlisten = listen<{
      kind: "starting" | "bound" | "status";
      workspace_id: string;
      chat_session_id: string;
      tab: TerminalTab;
    }>("agent-background-task", (event) => {
      if (!active) return;
      const { workspace_id: wsId, chat_session_id: sessionId, tab } = event.payload;
      const store = useAppStore.getState();
      store.upsertAgentTaskTerminalTab(wsId, sessionId, tab);
      const nextState = useAppStore.getState();
      const session = (nextState.sessionsByWorkspace[wsId] ?? []).find(
        (s) => s.id === sessionId,
      );
      if (session?.agent_status !== "Running") {
        const hasRunningBackground = (
          nextState.agentBackgroundTasksBySessionId[sessionId] ?? []
        ).some(isRunningBackgroundTask);
        nextState.updateChatSession(sessionId, {
          agent_status: hasRunningBackground ? "IdleWithBackground" : "Idle",
        });
      }
      syncWorkspaceTurnStatus(wsId);
    });
    return () => {
      active = false;
      unlisten.then((fn) => fn());
    };
  }, []);
}
