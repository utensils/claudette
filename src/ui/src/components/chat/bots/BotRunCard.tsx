import { useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useShallow } from "zustand/react/shallow";
import { stopWorkflowRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  WorkflowRunAgent,
  WorkflowRunChoice,
  WorkflowRunDetail,
} from "../../../types/workflowRuns";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { BotPictureView } from "../../settings/bots/BotPictureView";
import { AgentStatus, Button, Icon, type AgentStatusState } from "../../ui";
import { MessageMarkdown } from "../MessageMarkdown";
import { answerForChat, answerMarkdown, answerWithoutFindings } from "./botAnswer";
import {
  agentRunState,
  botName,
  botPicture,
  botRunState,
  currentAgents,
  earlierAnswers,
  sessionAsks,
  type BotRunState,
} from "./botRunModel";
import { CombinedFindings } from "./CombinedFindings";
import { RunQuestion } from "./RunQuestion";
import { botAnswerUsed, sendAnswerToChat } from "./sendAnswerToChat";
import { applyWorkflowRun } from "./workflowRunsLoader";
import styles from "./Bots.module.css";

const GLYPH: Record<BotRunState, AgentStatusState> = {
  working: "running",
  waiting: "idle",
  needs_you: "needs-you",
  done: "done",
  failed: "stopped",
  stopped: "stopped",
};

const STATE_KEY = {
  working: "bot_state_working",
  waiting: "bot_state_waiting",
  needs_you: "bot_state_needs_you",
  done: "bot_state_done",
  failed: "bot_state_failed",
  stopped: "bot_state_stopped",
} as const satisfies Record<BotRunState, string>;

const NOT_READ_ONLY = "not_read_only:";

/** Why a bot gave no answer. Unknown reasons show as they are. */
function failureText(
  reason: string | null,
  nameOf: (handle: string) => string,
  t: TFunction<"chat">,
): string {
  // Every bot of the step has this reason, so it names the one that edits.
  if (reason?.startsWith(NOT_READ_ONLY)) {
    return t("bot_failed_not_read_only", { name: nameOf(reason.slice(NOT_READ_ONLY.length).trim()) });
  }
  switch (reason) {
    case null:
      return t("bot_failed_unknown");
    case "time_limit":
      return t("bot_failed_time_limit");
    case "missing_report":
      return t("bot_failed_missing_report");
    case "still_running":
      return t("bot_failed_still_running");
    case "turn_error":
      return t("bot_failed_turn_error");
    case "workspace_not_trusted":
      return t("bot_error_not_trusted");
    default:
      return t("bot_failed_reason", { reason });
  }
}

/** What an editing bot waits for before it may begin. */
function WaitingFor({ run }: { run: WorkflowRunDetail }) {
  const { t } = useTranslation("chat");
  const [, kind, session] = /^(\w+):(.*)$/s.exec(run.waiting_for ?? "") ?? [];
  const name = useAppStore(
    (s) => s.sessionsByWorkspace[run.workspace_id]?.find((x) => x.id === session)?.name ?? null,
  );
  const holder = useAppStore((s) => s.workspaceEditors[run.workspace_id]?.kind);
  const here = session === run.origin_session_id;
  let text = t("bot_waits_workspace");
  if (kind === "chat" && here) text = t("bot_waits_this_chat");
  else if (kind === "chat" && name) text = t("bot_waits_chat", { name });
  else if (kind === "bot" && name) text = t("bot_waits_bot", { name });
  else if (kind === "bot" && !session && holder === "command") text = t("bot_waits_command");
  else if (kind === "bot" && !session && holder === "pull_request") text = t("bot_waits_pull_request");
  else if (kind === "remote_control" && here) text = t("bot_waits_remote_control_here");
  else if (kind === "remote_control" && name) text = t("bot_waits_remote_control", { name });
  return <p className={styles.problem}>{text}</p>;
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
  const chat = run.origin_session_id;
  const used = useAppStore((s) => chat !== null && botAnswerUsed(s, chat, run.id));
  const [error, setError] = useState<string | null>(null);
  const agents = useMemo(() => currentAgents(run), [run]);
  const earlier = useMemo(() => earlierAnswers(run), [run]);
  const nameOf = (handle: string) => {
    const agent = agents.find((a) => a.bot === handle);
    return agent ? botName(agent) : handle;
  };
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
    if (!chat || botAnswerUsed(useAppStore.getState(), chat, run.id)) return;
    setError(null);
    try {
      await sendAnswerToChat(chat, run.id, answerForChat(run, t));
    } catch (err) {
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
      {run.choice && <Choice choice={run.choice} />}
      {agents.map((agent) => (
        <BotResult
          key={agent.bot}
          agent={agent}
          state={agentRunState(agent, run, asking)}
          workspaceId={run.workspace_id}
          single={single}
          combined={run.combined !== null}
          nameOf={nameOf}
          stopButton={single && stopButton}
          openFile={openFile}
          resolveFilePath={resolveFilePath}
        />
      ))}
      {run.combined && (
        <CombinedFindings
          combined={run.combined}
          nameOf={nameOf}
          openFile={openFile}
          resolveFilePath={resolveFilePath}
        />
      )}
      {run.question && (
        <RunQuestion
          key={run.question.action_id}
          runId={run.id}
          question={run.question}
          nameOf={nameOf}
        />
      )}
      {earlier.length > 0 && (
        <details className={styles.earlier}>
          <summary>{t("bot_earlier_answers", { count: earlier.length })}</summary>
          <p className={styles.note}>{t("bot_earlier_answers_note")}</p>
          {earlier.map((agent) => (
            <div key={agent.action_id} data-earlier={agent.bot}>
              <bdi className={styles.title}>{botName(agent)}</bdi>
              <MessageMarkdown
                content={answerMarkdown(agent.report, t)}
                onOpenFile={openFile}
                resolveFilePath={resolveFilePath}
              />
            </div>
          ))}
        </details>
      )}
      {state === "waiting" && <WaitingFor run={run} />}
      {runProblem && <p className={styles.problem}>{runProblem}</p>}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
      {answered && run.ended_at !== null && (
        <footer className={styles.footer}>
          <Button size="sm" onClick={() => void sendToChat()} disabled={used}>
            {t(used ? "bot_sent_to_chat" : "bot_send_to_chat")}
          </Button>
          <span className={styles.note}>{t("bot_send_to_chat_note")}</span>
        </footer>
      )}
    </section>
  );
}

/** Which plugin chose the bots, and why these. */
function Choice({ choice }: { choice: WorkflowRunChoice }) {
  const { t } = useTranslation("chat");
  const plugin = [choice.plugin, choice.version].filter(Boolean).join(" ");
  return (
    <p className={styles.choice}>
      {t("bot_choice", { plugin })} <bdi>{choice.reason}</bdi>
    </p>
  );
}

function BotResult({
  agent,
  state,
  workspaceId,
  single,
  combined,
  nameOf,
  stopButton,
  openFile,
  resolveFilePath,
}: {
  agent: WorkflowRunAgent;
  state: BotRunState;
  workspaceId: string;
  single: boolean;
  /** Its findings are shown together with the others'. */
  combined: boolean;
  nameOf: (handle: string) => string;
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
        <AgentStatus state={GLYPH[state]} decorative />
        <BotPictureView picture={botPicture(agent)} />
        <bdi className={styles.title}>{botName(agent)}</bdi>
        <span className={styles.state} role={single ? "status" : undefined}>
          {t(STATE_KEY[state])}
        </span>
        {agent.attempt > 1 && (
          <span className={styles.state}>{t("bot_attempt", { count: agent.attempt })}</span>
        )}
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
            content={combined ? answerWithoutFindings(agent.report, t) : answerMarkdown(agent.report, t)}
            onOpenFile={openFile}
            resolveFilePath={resolveFilePath}
          />
        </div>
      )}
      {state === "failed" && <p className={styles.problem}>{failureText(agent.error, nameOf, t)}</p>}
    </div>
  );
}
