import { useMemo, useState } from "react";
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
  const [sending, setSending] = useState(false);
  const [sent, setSent] = useState(false);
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
    if (!chat || sending) return;
    setSending(true);
    setError(null);
    try {
      await sendAnswerToChat(chat, answerForChat(run, t));
      setSent(true);
    } catch (err) {
      setError(t("bot_send_failed", { message: factoryErrorMessage(err) }));
    } finally {
      setSending(false);
    }
  };

  return (
    <section className={styles.card} aria-label={t("bot_card_label")} data-state={state}>
      <header className={styles.header}>
        <AgentStatus state={GLYPH[state]} decorative />
        <bdi className={styles.title}>{names}</bdi>
        <span className={styles.state} role="status">
          {t(STATE_KEY[state])}
        </span>
        {run.ended_at === null && (
          <span className={styles.end}>
            <Button
              size="sm"
              icon={<Icon name="stop" size={14} />}
              onClick={() => void stop()}
              disabled={stopping}
            >
              {t("bot_stop")}
            </Button>
          </span>
        )}
      </header>
      {agents.map((agent) => (
        <BotResult
          key={agent.bot}
          agent={agent}
          state={agentRunState(agent, run, asking)}
          workspaceId={run.workspace_id}
          openFile={openFile}
          resolveFilePath={resolveFilePath}
        />
      ))}
      {agents.length === 0 && run.error && <p className={styles.problem}>{run.error}</p>}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
      {answered && run.ended_at !== null && (
        <footer className={styles.footer}>
          <Button size="sm" onClick={() => void sendToChat()} disabled={sending || sent}>
            {t(sent ? "bot_sent_to_chat" : "bot_send_to_chat")}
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
  openFile,
  resolveFilePath,
}: {
  agent: WorkflowRunAgent;
  state: BotRunState;
  workspaceId: string;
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
        <BotPictureView picture={botPicture(agent)} />
        <bdi className={styles.title}>{botName(agent)}</bdi>
        <span className={styles.state}>{t(STATE_KEY[state])}</span>
        {canOpen && (
          <span className={styles.end}>
            {state === "needs_you" ? (
              <Button size="sm" variant="primary" onClick={open}>
                {t("bot_answer_question")}
              </Button>
            ) : (
              <Button size="sm" variant="ghost" onClick={open}>
                {t("bot_open_session")}
              </Button>
            )}
          </span>
        )}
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
