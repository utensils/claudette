import type { StateCreator } from "zustand";
import {
  MAX_BOTS_PER_MESSAGE,
  sameBot,
  type BotRef,
} from "../../components/chat/bots/botMessage";
import type { WorkflowRunDetail, WorkspaceEditor } from "../../types/workflowRuns";
import type { AppState } from "../useAppStore";
import type { QueuedMessage } from "./agentInteractionSlice";

export type AddComposerBotResult = "added" | "duplicate" | "full";

export interface BotsSlice {
  /** Bot pills per chat session. In memory, like `chatDrafts`. */
  composerBots: Record<string, BotRef[]>;
  addComposerBot: (sessionId: string, bot: BotRef) => AddComposerBotResult;
  removeComposerBot: (sessionId: string, handle: string) => void;

  /** Sessions whose composer is starting bots. Set before anything is
   *  awaited, so one message cannot start them twice. */
  botsStarting: Record<string, boolean>;
  setBotsStarting: (sessionId: string, starting: boolean) => void;
  /** Why the last bot message of a session did not start its bots. */
  botSendErrors: Record<string, string>;
  setBotSendError: (sessionId: string, error: string | null) => void;
  /** Put a queued message that was not sent back at the front, and hold the
   *  queue so that it does not try again by itself, unless `hold` is false. */
  returnQueuedMessage: (sessionId: string, message: QueuedMessage, hold?: boolean) => void;

  /** Runs whose answer went to the chat's agent, or is on its way, per chat.
   *  An answer that waits in the queue is not here: see `botAnswerUsed`. In
   *  memory; rolling the chat back forgets them, as it may remove the answer. */
  botAnswersSent: Record<string, Record<string, "sending" | "sent">>;
  setBotAnswerSent: (sessionId: string, runId: string, state: "sending" | "sent" | null) => void;

  /** Bot runs per workspace, oldest first. */
  workflowRuns: Record<string, WorkflowRunDetail[]>;
  upsertWorkflowRuns: (workspaceId: string, runs: readonly WorkflowRunDetail[]) => void;
  /** Workspaces whose runs could not be read. */
  workflowRunsFailed: Record<string, boolean>;
  setWorkflowRunsFailed: (workspaceId: string, failed: boolean) => void;

  /** The bot that edits files in each workspace, if one does. */
  workspaceEditors: Record<string, WorkspaceEditor>;
  setWorkspaceEditor: (workspaceId: string, editor: WorkspaceEditor | null) => void;
}

function without<T>(record: Record<string, T>, key: string): Record<string, T> {
  const next = { ...record };
  delete next[key];
  return next;
}

/** A read can end after its workspace was removed, and must not bring its
 *  entries back. */
const isGone = (s: AppState, workspaceId: string) =>
  !s.workspaces.some((w) => w.id === workspaceId);

/** What the store holds of the bot runs of workspaces that are being removed,
 *  without them. For the `set` that removes the workspaces. */
export function withoutBotRuns(
  s: AppState,
  workspaceIds: readonly string[],
): Pick<BotsSlice, "workflowRuns" | "workflowRunsFailed" | "workspaceEditors"> {
  const drop = <T>(record: Record<string, T>) =>
    workspaceIds.reduce((rest, id) => without(rest, id), record);
  return {
    workflowRuns: drop(s.workflowRuns),
    workflowRunsFailed: drop(s.workflowRunsFailed),
    workspaceEditors: drop(s.workspaceEditors),
  };
}

/** The pills after the owner added or removed one. Another draft comes with
 *  its own pills: `replaceComposerDraft`. */
const withBots = (sessionId: string, bots: readonly BotRef[]) => (s: AppState) => ({
  composerBots:
    bots.length === 0
      ? without(s.composerBots, sessionId)
      : { ...s.composerBots, [sessionId]: [...bots] },
  botSendErrors: without(s.botSendErrors, sessionId),
});

export const createBotsSlice: StateCreator<AppState, [], [], BotsSlice> = (set, get) => ({
  composerBots: {},
  addComposerBot: (sessionId, bot) => {
    const existing = get().composerBots[sessionId] ?? [];
    if (existing.some((b) => sameBot(b.handle, bot.handle))) return "duplicate";
    if (existing.length >= MAX_BOTS_PER_MESSAGE) return "full";
    set(withBots(sessionId, [...existing, bot]));
    return "added";
  },
  removeComposerBot: (sessionId, handle) =>
    set(
      withBots(
        sessionId,
        (get().composerBots[sessionId] ?? []).filter((b) => !sameBot(b.handle, handle)),
      ),
    ),

  botsStarting: {},
  setBotsStarting: (sessionId, starting) =>
    set((s) => ({
      botsStarting: starting
        ? { ...s.botsStarting, [sessionId]: true }
        : without(s.botsStarting, sessionId),
    })),
  botSendErrors: {},
  setBotSendError: (sessionId, error) =>
    set((s) => ({
      botSendErrors:
        error === null
          ? without(s.botSendErrors, sessionId)
          : { ...s.botSendErrors, [sessionId]: error },
    })),
  returnQueuedMessage: (sessionId, message, hold = true) =>
    set((s) => ({
      queuedMessages: {
        ...s.queuedMessages,
        [sessionId]: [message, ...(s.queuedMessages[sessionId] ?? [])],
      },
      queuedMessageAutoDispatchPaused: {
        ...s.queuedMessageAutoDispatchPaused,
        [sessionId]: hold,
      },
    })),

  botAnswersSent: {},
  setBotAnswerSent: (sessionId, runId, state) =>
    set((s) => {
      const known = s.botAnswersSent[sessionId] ?? {};
      // The chat was closed or rolled back while the answer was on its way.
      if (state !== "sending" && !known[runId]) return s;
      const chat = without(known, runId);
      if (state !== null) chat[runId] = state;
      return { botAnswersSent: { ...s.botAnswersSent, [sessionId]: chat } };
    }),

  workflowRuns: {},
  upsertWorkflowRuns: (workspaceId, runs) =>
    set((s) => {
      if (isGone(s, workspaceId)) return s;
      const byId = new Map((s.workflowRuns[workspaceId] ?? []).map((r) => [r.id, r]));
      for (const run of runs) byId.set(run.id, run);
      const next = [...byId.values()].sort(
        (a, b) => Date.parse(a.created_at) - Date.parse(b.created_at),
      );
      return { workflowRuns: { ...s.workflowRuns, [workspaceId]: next } };
    }),
  workspaceEditors: {},
  setWorkspaceEditor: (workspaceId, editor) =>
    set((s) => {
      if (isGone(s, workspaceId)) return s;
      if (editor === null && !s.workspaceEditors[workspaceId]) return s;
      return {
        workspaceEditors: editor
          ? { ...s.workspaceEditors, [workspaceId]: editor }
          : without(s.workspaceEditors, workspaceId),
      };
    }),
  workflowRunsFailed: {},
  setWorkflowRunsFailed: (workspaceId, failed) =>
    set((s) =>
      isGone(s, workspaceId) || (s.workflowRunsFailed[workspaceId] ?? false) === failed
        ? s
        : {
            workflowRunsFailed: failed
              ? { ...s.workflowRunsFailed, [workspaceId]: true }
              : without(s.workflowRunsFailed, workspaceId),
          },
    ),
});
