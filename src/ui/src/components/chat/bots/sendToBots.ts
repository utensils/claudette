import i18n from "../../../i18n";
import { startBotRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { QueuedMessage } from "../../../stores/useAppStore";
import type { WorkflowRunAgent, WorkflowRunDetail } from "../../../types/workflowRuns";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { isBotMessage, parseBotMessage, type BotMessage } from "./botMessage";
import { refreshWorkflowRun } from "./workflowRunsLoader";

/** Why bots did not start, in the owner's language. */
export function botStartErrorText(err: unknown): string {
  const t = i18n.getFixedT(null, "chat");
  const message = factoryErrorMessage(err);
  switch (factoryErrorCode(err)) {
    case "bot_unknown":
      return t("bot_error_unknown");
    case "bot_workspace_not_trusted":
      return t("bot_error_not_trusted");
    case "bot_needs_approval":
    case "bot_approval_outdated":
      return t("bot_error_needs_approval");
    case "bot_approved_gone":
      return t("bot_error_approved_gone");
    case "bot_review_workspace":
      return t("bot_error_review_workspace");
    case "bot_edits_alone":
      return t("bot_error_edits_alone");
    case "bot_called_from_bot":
      return t("bot_error_from_bot");
    default:
      return t("bot_error_start", { message });
  }
}

function sessionPlace(sessionId: string) {
  const state = useAppStore.getState();
  for (const [workspaceId, sessions] of Object.entries(state.sessionsByWorkspace)) {
    const session = sessions.find((s) => s.id === sessionId);
    if (!session) continue;
    const workspace = state.workspaces.find((w) => w.id === workspaceId);
    return {
      workspaceId,
      running: session.agent_status === "Running",
      remote: Boolean(workspace?.remote_connection_id),
    };
  }
  return null;
}

/** What is known of a run before it is read, so its message shows at once. */
function startedRun(
  runId: string,
  workspaceId: string,
  sessionId: string,
  { body, bots }: BotMessage,
): WorkflowRunDetail {
  const now = new Date().toISOString();
  const agent = (handle: string): WorkflowRunAgent => ({
    run_id: runId,
    action_id: `starting:${handle}`,
    step: "",
    visit: 1,
    round: 1,
    attempt: 1,
    bot: handle,
    bot_config: null,
    chat_session_id: null,
    commit: null,
    result_commit: null,
    status: "pending",
    deadline: null,
    outcome: null,
    report: null,
    error: null,
    created_at: now,
    started_at: null,
    finished_at: null,
  });
  return {
    id: runId,
    workspace_id: workspaceId,
    origin_kind: "chat_session",
    origin_session_id: sessionId,
    origin_message_id: null,
    message: body,
    quote: null,
    status: "pending",
    waiting_for: null,
    end_reason: null,
    error: null,
    created_at: now,
    updated_at: now,
    ended_at: null,
    agents: bots.map((b) => agent(b.handle)),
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
  };
}

/**
 * Start the bots of `message` and return the run. Throws only when nothing
 * was started. The chat's agent is not told, and the chat does not count as
 * running.
 */
export async function startBots(sessionId: string, message: BotMessage): Promise<string> {
  const t = i18n.getFixedT(null, "chat");
  const place = sessionPlace(sessionId);
  if (!place) throw new Error(`Chat session ${sessionId} is not attached to a workspace`);
  if (place.remote) throw new Error(t("bot_error_remote"));
  if (message.body.trim() === "") throw new Error(t("bot_error_no_message"));
  const { workspaceId } = place;
  let runId: string;
  try {
    const started = await startBotRun({
      workspace_id: workspaceId,
      chat_session_id: sessionId,
      chat_message_id: null,
      message: message.body,
      quote: null,
      handles: message.bots.map((b) => b.handle),
    });
    runId = started.run_id;
  } catch (err) {
    throw new Error(botStartErrorText(err));
  }
  // From here on the bots are at work, so nothing may fail or start them again.
  const store = useAppStore.getState();
  const known = store.workflowRuns[workspaceId]?.some((r) => r.id === runId);
  if (!known) store.upsertWorkflowRuns(workspaceId, [startedRun(runId, workspaceId, sessionId, message)]);
  void refreshWorkflowRun(runId);
  return runId;
}

/**
 * Send a message that was already taken off the queue (or never was on it).
 * When its bots do not start it goes to the front of the queue, held, with the
 * reason above the composer.
 */
export async function sendTakenBotMessage(sessionId: string, message: QueuedMessage): Promise<void> {
  const call = parseBotMessage(message.content);
  const store = useAppStore.getState();
  try {
    if (!call) throw new Error("The message names no bot");
    await startBots(sessionId, call);
    store.setBotSendError(sessionId, null);
  } catch (err) {
    store.returnQueuedMessage(sessionId, message);
    store.setBotSendError(sessionId, factoryErrorMessage(err));
  }
}

/**
 * The chat's send and steer paths ask this first. False means the message is
 * for the chat's agent. A bot message waits its turn in the queue while the
 * agent works, unless it is to go `now`; it never steers the running turn.
 */
export async function routeBotMessage(
  sessionId: string,
  content: string,
  { now = false }: { now?: boolean } = {},
): Promise<boolean> {
  if (!isBotMessage(content)) return false;
  if (!now && sessionPlace(sessionId)?.running) {
    useAppStore.getState().setQueuedMessage(sessionId, content);
  } else {
    await sendTakenBotMessage(sessionId, { id: crypto.randomUUID(), content });
  }
  return true;
}

/**
 * "Send now" on a queued message. False when it is for the chat's agent. The
 * clicked message decides that, not the queue: one that has just been sent is
 * no longer there, and must not go to the chat's agent instead.
 */
export async function sendQueuedBotMessage(
  sessionId: string,
  clicked: QueuedMessage,
): Promise<boolean> {
  if (!isBotMessage(clicked.content)) return false;
  const store = useAppStore.getState();
  const message = store.queuedMessages[sessionId]?.find((m) => m.id === clicked.id);
  if (!message) return true;
  // Taken off first, so neither a second click nor the idle drain sends it too.
  store.removeQueuedMessage(sessionId, message.id);
  await sendTakenBotMessage(sessionId, message);
  return true;
}
