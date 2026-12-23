import type { StateCreator } from "zustand";
import {
  MAX_BOTS_PER_MESSAGE,
  sameBot,
  type BotRef,
} from "../../components/chat/bots/botMessage";
import type { WorkflowRunDetail } from "../../types/workflowRuns";
import type { AppState } from "../useAppStore";
import type { QueuedMessage } from "./agentInteractionSlice";

export type AddComposerBotResult = "added" | "duplicate" | "full";

export interface BotsSlice {
  /** Bot pills per chat session. In memory, like `chatDrafts`. */
  composerBots: Record<string, BotRef[]>;
  addComposerBot: (sessionId: string, bot: BotRef) => AddComposerBotResult;
  removeComposerBot: (sessionId: string, handle: string) => void;
  setComposerBots: (sessionId: string, bots: readonly BotRef[]) => void;

  /** Sessions whose composer is starting bots. Set before anything is
   *  awaited, so one message cannot start them twice. */
  botsStarting: Record<string, boolean>;
  setBotsStarting: (sessionId: string, starting: boolean) => void;
  /** The composer text a bot message was sent from. A mounted composer that
   *  still shows it clears it. */
  botMessageSent: Record<string, { count: number; text: string }>;
  noteBotMessageSent: (sessionId: string, text: string) => void;
  /** Why the last bot message of a session did not start its bots. */
  botSendErrors: Record<string, string>;
  setBotSendError: (sessionId: string, error: string | null) => void;
  /** Put a queued message whose bots did not start back at the front, and
   *  hold the queue so that it does not try again by itself. */
  returnQueuedMessage: (sessionId: string, message: QueuedMessage) => void;

  /** Bot runs per workspace, oldest first. */
  workflowRuns: Record<string, WorkflowRunDetail[]>;
  upsertWorkflowRuns: (workspaceId: string, runs: readonly WorkflowRunDetail[]) => void;
  /** Workspaces whose runs could not be read. */
  workflowRunsFailed: Record<string, boolean>;
  setWorkflowRunsFailed: (workspaceId: string, failed: boolean) => void;
}

function without<T>(record: Record<string, T>, key: string): Record<string, T> {
  const next = { ...record };
  delete next[key];
  return next;
}

export const createBotsSlice: StateCreator<AppState, [], [], BotsSlice> = (set, get) => ({
  composerBots: {},
  addComposerBot: (sessionId, bot) => {
    const existing = get().composerBots[sessionId] ?? [];
    if (existing.some((b) => sameBot(b.handle, bot.handle))) return "duplicate";
    if (existing.length >= MAX_BOTS_PER_MESSAGE) return "full";
    get().setComposerBots(sessionId, [...existing, bot]);
    return "added";
  },
  removeComposerBot: (sessionId, handle) =>
    get().setComposerBots(
      sessionId,
      (get().composerBots[sessionId] ?? []).filter((b) => !sameBot(b.handle, handle)),
    ),
  setComposerBots: (sessionId, bots) =>
    set((s) => {
      if (bots.length === 0 && !s.composerBots[sessionId]) return s;
      return {
        composerBots:
          bots.length === 0
            ? without(s.composerBots, sessionId)
            : { ...s.composerBots, [sessionId]: [...bots] },
        botSendErrors: without(s.botSendErrors, sessionId),
      };
    }),

  botsStarting: {},
  setBotsStarting: (sessionId, starting) =>
    set((s) => ({
      botsStarting: starting
        ? { ...s.botsStarting, [sessionId]: true }
        : without(s.botsStarting, sessionId),
    })),
  botMessageSent: {},
  noteBotMessageSent: (sessionId, text) =>
    set((s) => ({
      botMessageSent: {
        ...s.botMessageSent,
        [sessionId]: { count: (s.botMessageSent[sessionId]?.count ?? 0) + 1, text },
      },
    })),
  botSendErrors: {},
  setBotSendError: (sessionId, error) =>
    set((s) => ({
      botSendErrors:
        error === null
          ? without(s.botSendErrors, sessionId)
          : { ...s.botSendErrors, [sessionId]: error },
    })),
  returnQueuedMessage: (sessionId, message) =>
    set((s) => ({
      queuedMessages: {
        ...s.queuedMessages,
        [sessionId]: [message, ...(s.queuedMessages[sessionId] ?? [])],
      },
      queuedMessageAutoDispatchPaused: {
        ...s.queuedMessageAutoDispatchPaused,
        [sessionId]: true,
      },
    })),

  workflowRuns: {},
  upsertWorkflowRuns: (workspaceId, runs) =>
    set((s) => {
      const byId = new Map((s.workflowRuns[workspaceId] ?? []).map((r) => [r.id, r]));
      for (const run of runs) byId.set(run.id, run);
      const next = [...byId.values()].sort(
        (a, b) => Date.parse(a.created_at) - Date.parse(b.created_at),
      );
      return { workflowRuns: { ...s.workflowRuns, [workspaceId]: next } };
    }),
  workflowRunsFailed: {},
  setWorkflowRunsFailed: (workspaceId, failed) =>
    set((s) =>
      (s.workflowRunsFailed[workspaceId] ?? false) === failed
        ? s
        : {
            workflowRunsFailed: failed
              ? { ...s.workflowRunsFailed, [workspaceId]: true }
              : without(s.workflowRunsFailed, workspaceId),
          },
    ),
});
