import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useShallow } from "zustand/react/shallow";
import { stopWorkflowRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunAgent, WorkflowRunDetail } from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { BotPictureView } from "../../settings/bots/BotPictureView";
import { AgentStatus, Button, Icon, type AgentStatusState } from "../../ui";
import { MessageMarkdown } from "../MessageMarkdown";
import { answerForChat, answerMarkdown } from "./botAnswer";
import {
  agentRunState,
  botName,
  botPicture,
  botRunState,
  currentAgents,
  sessionAsks,
  type BotRunState,
} from "./botRunModel";
import { sendAnswerToChat } from "./sendAnswerToChat";
import { applyWorkflowRun } from "./workflowRunsLoader";
import styles from "./Bots.module.css";

const GLYPH: Record<BotRunState, AgentStatusState> = {
  working: "running",
  needs_you: "needs-you",
  done: "done",
  failed: "stopped",
  stopped: "stopped",
};

const STATE_KEY = {
  working: "bot_state_working",
  needs_you: "bot_state_needs_you",
  done: "bot_state_done",
  failed: "bot_state_failed",
  stopped: "bot_state_stopped",
} as const satisfies Record<BotRunState, string>;

/** Why a bot gave no answer. Unknown reasons show as they are. */
function failureText(reason: string | null, t: TFunction<"chat">): string {
  switch (reason) {
    case null:
      return t("bot_failed_unknown");
    case "time_limit":
      return t("bot_failed_time_limit");
    case "missing_report":
      return t("bot_failed_missing_report");
    case "turn_error":
      return t("bot_failed_turn_error");
    default:
      return t("bot_failed_reason", { reason });
  }
}

/** What the bots called by one message are doing, and their answers. */
export function BotRunCard({
  run,
  openFile,
  resolveFilePath,
}: {
  run: WorkflowRunDetail;
  openFile?: (path: string) => boolean;
  resolveFilePath?: (path: string) => string | null;
}) {
  const { t } = useTranslation("chat");
  const [stopping, setStopping] = useState(false);
  // In the store, so that coming back to the chat does not offer it again.
  const sent = useAppStore((s) => s.botAnswersSent[run.origin_session_id ?? ""]?.[run.id]);
  const [error, setError] = useState<string | null>(null);
  const agents = useMemo(() => currentAgents(run), [run]);
  const askingIds = useAppStore(
    useShallow((s) =>
      agents.flatMap((a) =>
        a.chat_session_id && sessionAsks(s, run.workspace_id, a.chat_session_id)
          ? [a.chat_session_id]
          : [],
      ),
    ),
  );
  const asking = useMemo(() => new Set(askingIds), [askingIds]);
  const state = botRunState(run, asking);
  const names = agents.map(botName).join(", ") || t("bot_card_label");
  const answered = agents.some((a) => a.status === "finished");

  // Why the run itself failed, unless every bot answered or a bot says it.
  const runProblem =
    agents.every((a) => a.status === "finished" || a.error === run.error) && agents.length > 0
      ? null
      : run.error;

  const stop = async () => {
    setStopping(true);
    setError(null);
    try {
      applyWorkflowRun(await stopWorkflowRun(run.id));
    } catch (err) {
      setError(t("bot_stop_failed", { message: factoryErrorMessage(err) }));
    } finally {
      setStopping(false);
    }
  };

  const sendToChat = async () => {
    const chat = run.origin_session_id;
    const { botAnswersSent, setBotAnswerSent } = useAppStore.getState();
    if (!chat || botAnswersSent[chat]?.[run.id]) return;
    setBotAnswerSent(chat, run.id, "sending");
    setError(null);
    try {
      await sendAnswerToChat(chat, answerForChat(run, t));
      setBotAnswerSent(chat, run.id, "sent");
    } catch (err) {
      setBotAnswerSent(chat, run.id, null);
      setError(t("bot_send_failed", { message: factoryErrorMessage(err) }));
    }
  };

  // One bot needs no line for the whole card above its own.
  const single = agents.length === 1;
  const stopButton = run.ended_at === null && (
    <Button
      size="sm"
      icon={<Icon name="stop" size={14} />}
      onClick={() => void stop()}
      disabled={stopping}
    >
      {t("bot_stop")}
    </Button>
  );

  return (
    <section className={styles.card} aria-label={t("bot_card_label")} data-state={state}>
      {!single && (
        <header className={styles.header}>
          <AgentStatus state={GLYPH[state]} decorative />
          <bdi className={styles.title}>{names}</bdi>
          <span className={styles.state} role="status">
            {t(STATE_KEY[state])}
          </span>
          {stopButton && <span className={styles.end}>{stopButton}</span>}
        </header>
      )}
      {agents.map((agent) => (
        <BotResult
          key={agent.bot}
          agent={agent}
          state={agentRunState(agent, run, asking)}
          workspaceId={run.workspace_id}
          single={single}
          stopButton={single && stopButton}
          openFile={openFile}
          resolveFilePath={resolveFilePath}
        />
      ))}
      {runProblem && <p className={styles.problem}>{runProblem}</p>}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
      {answered && run.ended_at !== null && (
        <footer className={styles.footer}>
          <Button size="sm" onClick={() => void sendToChat()} disabled={sent !== undefined}>
            {t(sent === "sent" ? "bot_sent_to_chat" : "bot_send_to_chat")}
          </Button>
          <span className={styles.note}>{t("bot_send_to_chat_note")}</span>
        </footer>
      )}
    </section>
  );
}

function BotResult({
  agent,
  state,
  workspaceId,
  single,
  stopButton,
  openFile,
  resolveFilePath,
}: {
  agent: WorkflowRunAgent;
  state: BotRunState;
  workspaceId: string;
  single: boolean;
  stopButton: ReactNode;
  openFile?: (path: string) => boolean;
  resolveFilePath?: (path: string) => string | null;
}) {
  const { t } = useTranslation("chat");
  const session = agent.chat_session_id;
  // A closed tab is no longer in the list, so there is nothing to open.
  const canOpen = useAppStore(
    (s) =>
      session !== null &&
      (s.sessionsByWorkspace[workspaceId] ?? []).some((x) => x.id === session && x.status === "Active"),
  );
  const open = () => {
    if (session) useAppStore.getState().selectSession(workspaceId, session);
  };
  return (
    <div className={styles.bot} data-bot={agent.bot} data-state={state}>
      <div className={styles.botHeader}>
        {single && <AgentStatus state={GLYPH[state]} decorative />}
        <BotPictureView picture={botPicture(agent)} />
        <bdi className={styles.title}>{botName(agent)}</bdi>
        <span className={styles.state} role={single ? "status" : undefined}>
          {t(STATE_KEY[state])}
        </span>
        <span className={styles.end}>
          {canOpen &&
            (state === "needs_you" ? (
              <Button size="sm" variant="primary" onClick={open}>
                {t("bot_answer_question")}
              </Button>
            ) : (
              <Button size="sm" variant="ghost" onClick={open}>
                {t("bot_open_session")}
              </Button>
            ))}
          {stopButton}
        </span>
      </div>
      {state === "done" && (
        <div className={styles.answer}>
          <MessageMarkdown
            content={answerMarkdown(agent.report, t)}
            onOpenFile={openFile}
            resolveFilePath={resolveFilePath}
          />
        </div>
      )}
      {state === "failed" && <p className={styles.problem}>{failureText(agent.error, t)}</p>}
    </div>
  );
}
