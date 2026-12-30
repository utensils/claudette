import type { StateCreator } from "zustand";
import type { AttachmentInput } from "../../types";
import type { AppState } from "../useAppStore";
import type { QuestionOption } from "../../utils/questionOption";
import { subagentSessionKey } from "../../types/subagent";

export interface AgentQuestionItem {
  header?: string;
  question: string;
  options: QuestionOption[];
  multiSelect?: boolean;
  optional?: boolean;
}

export interface AgentQuestion {
  sessionId: string;
  toolUseId: string;
  questions: AgentQuestionItem[];
}

export interface PlanApproval {
  sessionId: string;
  toolUseId: string;
  planFilePath: string | null;
  allowedPrompts: Array<{ tool: string; prompt: string }>;
  source?: "claude" | "codex";
  planContent?: string | null;
}

export type AgentApprovalKind = "commandExecution" | "fileChange" | "permissions" | "toolUse";

export interface AgentApprovalDetail {
  labelKey:
    | "command"
    | "cwd"
    | "path"
    | "permissions"
    | "reason"
    | "operation"
    // Pi `write` / `edit` approvals carry the full proposed content
    // (`newText`) and, for edits, the text being replaced (`oldText`).
    // Surface them so the user can audit the mutation before granting
    // permission — the approval card was previously rendering only
    // path + reason for Pi file changes, which defeated the audit
    // purpose of the prompt.
    | "oldText"
    | "newText"
    // A Claude tool request: which tool, and its whole input.
    | "tool"
    | "input";
  value: string;
}

export interface AgentApprovalOption {
  optionId: string;
  label: string;
  kind: string;
}

export interface AgentApproval {
  sessionId: string;
  toolUseId: string;
  kind: AgentApprovalKind;
  details: AgentApprovalDetail[];
  supportsDenyReason?: boolean;
  // Display name of the agent that originated the approval — used to
  // interpolate `{{agent}}` in the localized description ("Pi wants
  // approval…" vs. "Codex wants approval…"). The Pi sidecar sets this
  // to `Pi`; Codex's own approvals leave it absent and the card falls
  // back to `Codex` for the existing wording.
  agentLabel?: string;
  /** Native ACP permission options when the server offers finer-grained choices
   *  such as `allow_once` vs `allow_always`. */
  options?: AgentApprovalOption[];
  /** Security warning surfaced by Antigravity (`agy.security.warning`). */
  securityWarning?: string;
}

/**
 * Per-workspace state for the in-chat Cmd/Ctrl+F search bar.
 * `query` is preserved when the bar is closed so re-opening with the same
 * workspace selected restores the previous search.
 * `matchIndex` is the active match's 0-based index across all hits in the
 * current workspace; -1 when there are no matches yet.
 */
export interface ChatSearchState {
  open: boolean;
  query: string;
  matchIndex: number;
}

export interface QueuedMessage {
  id: string;
  content: string;
  mentionedFiles?: string[];
  attachments?: AttachmentInput[];
  /** The bot run whose answer this message gives to the chat's agent. */
  answersRun?: string;
  /** The app sends this by itself, so it is not saved as the owner's words. */
  appSent?: boolean;
}

let queuedMessageFallbackCounter = 0;

function createQueuedMessageId(): string {
  const crypto = globalThis.crypto;
  if (crypto?.randomUUID) return crypto.randomUUID();
  if (crypto?.getRandomValues) {
    const values = new Uint32Array(4);
    crypto.getRandomValues(values);
    return `queued-${Array.from(values, (value) => value.toString(36)).join("-")}`;
  }
  queuedMessageFallbackCounter += 1;
  return `queued-${Date.now()}-${queuedMessageFallbackCounter}`;
}

export function syncSessionAttention(
  state: AppState,
  sessionId: string,
  nextSources: {
    agentQuestions?: Record<string, AgentQuestion>;
    planApprovals?: Record<string, PlanApproval>;
    agentApprovals?: Record<string, AgentApproval>;
    subagentControls?: AppState["subagentControls"];
  },
  connectionId?: string | null,
) {
  const agentQuestions = nextSources.agentQuestions ?? state.agentQuestions;
  const planApprovals = nextSources.planApprovals ?? state.planApprovals;
  const agentApprovals = nextSources.agentApprovals ?? state.agentApprovals;
  const hasPlan = Boolean(planApprovals[sessionId]);
  const hasAsk = Boolean(agentQuestions[sessionId] || agentApprovals[sessionId]);
  for (const [wsId, sessions] of Object.entries(state.sessionsByWorkspace)) {
    const idx = sessions.findIndex((session) => session.id === sessionId);
    if (idx >= 0) {
      const source = state.workspaces.find((ws) => ws.id === wsId)?.remote_connection_id ?? null;
      if (connectionId !== undefined && connectionId !== source) continue;
      const controls = nextSources.subagentControls ?? state.subagentControls;
      const needsAttention = hasPlan || hasAsk || Boolean(controls[subagentSessionKey(source, sessionId)]?.length);
      const updated = [...sessions];
      updated[idx] = {
        ...updated[idx],
        needs_attention: needsAttention,
        attention_kind: hasPlan ? "Plan" : needsAttention ? "Ask" : null,
      };
      return { ...state.sessionsByWorkspace, [wsId]: updated };
    }
  }
  return state.sessionsByWorkspace;
}

export interface AgentInteractionSlice {
  agentQuestions: Record<string, AgentQuestion>;
  setAgentQuestion: (q: AgentQuestion) => void;
  clearAgentQuestion: (sessionId: string) => void;

  planApprovals: Record<string, PlanApproval>;
  setPlanApproval: (p: PlanApproval) => void;
  clearPlanApproval: (sessionId: string) => void;

  /** The approval on screen, per session. */
  agentApprovals: Record<string, AgentApproval>;
  /** Approvals waiting behind it: parallel tool calls can each need one. */
  queuedAgentApprovals: Record<string, AgentApproval[]>;
  /** Show the approval, or queue it when another one is on screen. */
  setAgentApproval: (approval: AgentApproval) => void;
  /** Drop one approval and show the next, or all of the session's without a
   *  `toolUseId`. */
  clearAgentApproval: (sessionId: string, toolUseId?: string) => void;

  chatSearch: Record<string, ChatSearchState>;
  openChatSearch: (wsId: string) => void;
  closeChatSearch: (wsId: string) => void;
  setChatSearchQuery: (wsId: string, query: string) => void;
  setChatSearchMatchIndex: (wsId: string, idx: number) => void;

  queuedMessages: Record<string, QueuedMessage[]>;
  queuedMessageAutoDispatchPaused: Record<string, boolean>;
  queuedMessageEditing: Record<string, boolean>;
  queuedMessageSteering: Record<string, boolean>;
  queuedMessageSteeringContent: Record<string, string>;
  setQueuedMessage: (
    sessionId: string,
    content: string,
    mentionedFiles?: string[],
    attachments?: AttachmentInput[],
    answersRun?: string,
    appSent?: boolean,
  ) => void;
  updateQueuedMessage: (
    sessionId: string,
    queuedMessageId: string,
    updates: { content: string; mentionedFiles?: string[] | undefined },
  ) => void;
  removeQueuedMessage: (sessionId: string, queuedMessageId: string) => void;
  clearQueuedMessage: (sessionId: string) => void;
  setQueuedMessageAutoDispatchPaused: (sessionId: string, paused: boolean) => void;
  setQueuedMessageEditing: (sessionId: string, editing: boolean) => void;
  setQueuedMessageSteering: (
    sessionId: string,
    steering: boolean,
    content?: string | null,
  ) => void;
}

export const createAgentInteractionSlice: StateCreator<
  AppState,
  [],
  [],
  AgentInteractionSlice
> = (set) => ({
  agentQuestions: {},
  setAgentQuestion: (q) =>
    set((s) => ({
      agentQuestions: { ...s.agentQuestions, [q.sessionId]: q },
    })),
  clearAgentQuestion: (sessionId) =>
    set((s) => {
      const { [sessionId]: _, ...rest } = s.agentQuestions;
      const nextSessions = syncSessionAttention(s, sessionId, {
        agentQuestions: rest,
      });
      return { agentQuestions: rest, sessionsByWorkspace: nextSessions };
    }),

  planApprovals: {},
  setPlanApproval: (p) =>
    set((s) => ({
      planApprovals: { ...s.planApprovals, [p.sessionId]: p },
    })),
  clearPlanApproval: (sessionId) =>
    set((s) => {
      const { [sessionId]: _, ...rest } = s.planApprovals;
      const nextSessions = syncSessionAttention(s, sessionId, {
        planApprovals: rest,
      });
      return { planApprovals: rest, sessionsByWorkspace: nextSessions };
    }),

  agentApprovals: {},
  queuedAgentApprovals: {},
  setAgentApproval: (approval) =>
    set((s) => {
      const { sessionId, toolUseId } = approval;
      const shown = s.agentApprovals[sessionId];
      if (!shown || shown.toolUseId === toolUseId) {
        return { agentApprovals: { ...s.agentApprovals, [sessionId]: approval } };
      }
      const waiting = s.queuedAgentApprovals[sessionId] ?? [];
      const next = waiting.some((a) => a.toolUseId === toolUseId)
        ? waiting.map((a) => (a.toolUseId === toolUseId ? approval : a))
        : [...waiting, approval];
      return { queuedAgentApprovals: { ...s.queuedAgentApprovals, [sessionId]: next } };
    }),
  clearAgentApproval: (sessionId, toolUseId) =>
    set((s) => {
      const { [sessionId]: shown, ...restShown } = s.agentApprovals;
      const { [sessionId]: queued = [], ...restQueued } = s.queuedAgentApprovals;
      const left =
        toolUseId === undefined
          ? []
          : [...(shown ? [shown] : []), ...queued].filter((a) => a.toolUseId !== toolUseId);
      if (left.length > 0 && left.length === queued.length + 1) return s;
      if (toolUseId !== undefined && !shown) return s;
      const [first, ...waiting] = left;
      const agentApprovals = first ? { ...restShown, [sessionId]: first } : restShown;
      return {
        agentApprovals,
        queuedAgentApprovals: waiting.length ? { ...restQueued, [sessionId]: waiting } : restQueued,
        sessionsByWorkspace: syncSessionAttention(s, sessionId, { agentApprovals }),
      };
    }),

  chatSearch: {},
  openChatSearch: (wsId) =>
    set((s) => {
      const prev = s.chatSearch[wsId];
      return {
        chatSearch: {
          ...s.chatSearch,
          [wsId]: {
            open: true,
            query: prev?.query ?? "",
            matchIndex: prev?.matchIndex ?? -1,
          },
        },
      };
    }),
  closeChatSearch: (wsId) =>
    set((s) => {
      const prev = s.chatSearch[wsId];
      // Preserve query/matchIndex so re-opening restores the previous search.
      // Return the existing state reference for no-op paths so Zustand's
      // identity check skips the listener notification entirely.
      if (!prev) return s;
      if (!prev.open) return s;
      return {
        chatSearch: {
          ...s.chatSearch,
          [wsId]: { ...prev, open: false },
        },
      };
    }),
  setChatSearchQuery: (wsId, query) =>
    set((s) => {
      const prev = s.chatSearch[wsId] ?? {
        open: true,
        query: "",
        matchIndex: -1,
      };
      // Reset matchIndex on every query change — the new query produces a
      // fresh match set, so any prior index is meaningless.
      return {
        chatSearch: {
          ...s.chatSearch,
          [wsId]: { ...prev, query, matchIndex: -1 },
        },
      };
    }),
  setChatSearchMatchIndex: (wsId, idx) =>
    set((s) => {
      const prev = s.chatSearch[wsId];
      if (!prev) return s;
      if (prev.matchIndex === idx) return s;
      return {
        chatSearch: {
          ...s.chatSearch,
          [wsId]: { ...prev, matchIndex: idx },
        },
      };
    }),

  queuedMessages: {},
  queuedMessageAutoDispatchPaused: {},
  queuedMessageEditing: {},
  queuedMessageSteering: {},
  queuedMessageSteeringContent: {},
  setQueuedMessage: (sessionId, content, mentionedFiles, attachments, answersRun, appSent) =>
    set((s) => ({
      queuedMessages: {
        ...s.queuedMessages,
        [sessionId]: [
          ...(s.queuedMessages[sessionId] || []),
          {
            id: createQueuedMessageId(),
            content,
            mentionedFiles,
            attachments,
            ...(answersRun === undefined ? {} : { answersRun }),
            ...(appSent ? { appSent } : {}),
          },
        ],
      },
    })),
  updateQueuedMessage: (sessionId, queuedMessageId, updates) =>
    set((s) => {
      const messages = s.queuedMessages[sessionId];
      if (!messages) return s;

      let didUpdate = false;
      const nextMessages = messages.map((message) => {
        if (message.id !== queuedMessageId) return message;
        didUpdate = true;
        if (!Object.prototype.hasOwnProperty.call(updates, "mentionedFiles")) {
          return { ...message, content: updates.content };
        }
        const { mentionedFiles: _, ...messageWithoutMentionedFiles } = message;
        return updates.mentionedFiles
          ? { ...messageWithoutMentionedFiles, ...updates }
          : { ...messageWithoutMentionedFiles, content: updates.content };
      });
      if (!didUpdate) return s;

      return {
        queuedMessages: {
          ...s.queuedMessages,
          [sessionId]: nextMessages,
        },
      };
    }),
  removeQueuedMessage: (sessionId, queuedMessageId) =>
    set((s) => {
      const remaining = (s.queuedMessages[sessionId] || []).filter(
        (message) => message.id !== queuedMessageId,
      );
      if (remaining.length === 0) {
        const { [sessionId]: _, ...rest } = s.queuedMessages;
        const {
          [sessionId]: _paused,
          ...pausedRest
        } = s.queuedMessageAutoDispatchPaused;
        const {
          [sessionId]: _editing,
          ...editingRest
        } = s.queuedMessageEditing;
        const {
          [sessionId]: _steering,
          ...steeringRest
        } = s.queuedMessageSteering;
        const {
          [sessionId]: _steeringContent,
          ...steeringContentRest
        } = s.queuedMessageSteeringContent;
        return {
          queuedMessages: rest,
          queuedMessageAutoDispatchPaused: pausedRest,
          queuedMessageEditing: editingRest,
          queuedMessageSteering: steeringRest,
          queuedMessageSteeringContent: steeringContentRest,
        };
      }
      return {
        queuedMessages: {
          ...s.queuedMessages,
          [sessionId]: remaining,
        },
      };
    }),
  clearQueuedMessage: (sessionId) =>
    set((s) => {
      const { [sessionId]: _, ...rest } = s.queuedMessages;
      const {
        [sessionId]: _paused,
        ...pausedRest
      } = s.queuedMessageAutoDispatchPaused;
      const {
        [sessionId]: _editing,
        ...editingRest
      } = s.queuedMessageEditing;
      const {
        [sessionId]: _steering,
        ...steeringRest
      } = s.queuedMessageSteering;
      const {
        [sessionId]: _steeringContent,
        ...steeringContentRest
      } = s.queuedMessageSteeringContent;
      return {
        queuedMessages: rest,
        queuedMessageAutoDispatchPaused: pausedRest,
        queuedMessageEditing: editingRest,
        queuedMessageSteering: steeringRest,
        queuedMessageSteeringContent: steeringContentRest,
      };
    }),
  setQueuedMessageAutoDispatchPaused: (sessionId, paused) =>
    set((s) => {
      const current = s.queuedMessageAutoDispatchPaused[sessionId] === true;
      if (current === paused) return s;
      if (!paused) {
        const {
          [sessionId]: _,
          ...rest
        } = s.queuedMessageAutoDispatchPaused;
        return { queuedMessageAutoDispatchPaused: rest };
      }
      return {
        queuedMessageAutoDispatchPaused: {
          ...s.queuedMessageAutoDispatchPaused,
          [sessionId]: true,
        },
      };
    }),
  setQueuedMessageEditing: (sessionId, editing) =>
    set((s) => {
      const current = s.queuedMessageEditing[sessionId] === true;
      if (current === editing) return s;
      if (!editing) {
        const {
          [sessionId]: _,
          ...rest
        } = s.queuedMessageEditing;
        return { queuedMessageEditing: rest };
      }
      return {
        queuedMessageEditing: {
          ...s.queuedMessageEditing,
          [sessionId]: true,
        },
      };
    }),
  setQueuedMessageSteering: (sessionId, steering, content) =>
    set((s) => {
      const current = s.queuedMessageSteering[sessionId] === true;
      const trimmedContent = content?.trim() ?? "";
      const currentContent = s.queuedMessageSteeringContent[sessionId] ?? "";
      if (current === steering && (!steering || currentContent === trimmedContent)) {
        return s;
      }
      if (!steering) {
        const {
          [sessionId]: _,
          ...rest
        } = s.queuedMessageSteering;
        const {
          [sessionId]: _content,
          ...contentRest
        } = s.queuedMessageSteeringContent;
        return {
          queuedMessageSteering: rest,
          queuedMessageSteeringContent: contentRest,
        };
      }
      const {
        [sessionId]: _content,
        ...contentRest
      } = s.queuedMessageSteeringContent;
      return {
        queuedMessageSteering: {
          ...s.queuedMessageSteering,
          [sessionId]: true,
        },
        queuedMessageSteeringContent: trimmedContent
          ? {
              ...s.queuedMessageSteeringContent,
              [sessionId]: trimmedContent,
            }
          : contentRest,
      };
    }),
});
