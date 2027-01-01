import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useShallow } from "zustand/react/shallow";
import { answerWorkflowRun, stopWorkflowRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail, WorkflowRunQuestion } from "../../../types/workflowRuns";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { botName, currentAgents, sessionAsks } from "../../chat/bots/botRunModel";
import { applyWorkflowRun } from "../../chat/bots/workflowRunsLoader";
import { AgentStatus, Button, Icon } from "../../ui";
import { localized, titleOf } from "../page/pageModel";
import { answerNeedsText, answerWord } from "./answerWords";
import { CommandProblemDetail } from "./CommandProblemDetail";
import { commandProblem } from "./commandText";
import { openWorkflowRun } from "./openWorkflowRun";
import { PullRequestButton } from "./PullRequestButton";
import { cardSteps, currentVisit, runSentence } from "./runCardModel";
import { RUN_PHASE_GLYPH, runPhase, runPhaseName, stepStatusName } from "./runStateText";
import styles from "./WorkflowRunCard.module.css";

type Workflow = NonNullable<WorkflowRunDetail["workflow"]>;

/** A workflow in its chat: one card that stays current. */
export function WorkflowRunCard({ run, workflow }: { run: WorkflowRunDetail; workflow: Workflow }) {
  const { t } = useTranslation("workflows");
  const { t: tRun } = useTranslation("workflowRun");
  const { t: tMap } = useTranslation("workflowMap");
  const definition = useMemo(
    () => localized(t, workflow.source, workflow.definition),
    [t, workflow],
  );
  const steps = useMemo(() => cardSteps(tMap, definition, run), [tMap, definition, run]);
  const phase = runPhase(run);
  const title = titleOf(definition, workflow);
  const words = useMemo(() => ({ t: tRun, tw: t }), [tRun, t]);
  const command = phase === "needs_you" ? commandProblem(words, definition, run, run.question?.problem) : null;
  // A bot at work may have a question of its own, asked in its own chat.
  const asking = useAppStore(
    useShallow((s) =>
      run.ended_at !== null
        ? []
        : currentAgents(run).flatMap((a) =>
            a.status === "running" &&
            a.chat_session_id &&
            sessionAsks(s, run.workspace_id, a.chat_session_id)
              ? [a.chat_session_id]
              : [],
          ),
    ),
  );
  /** Said when an answer given here was not the one taken. */
  const [notice, setNotice] = useState<{ actionId: string; text: string } | null>(null);
  const comments = useAppStore((s) => s.workflowComments);
  const unsent = Object.entries(comments).filter(([, c]) => c.runId === run.id && c.closed);
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [stopping, setStopping] = useState(false);
  // Keeping it running gives focus back to Stop.
  const stopButton = useRef<HTMLButtonElement>(null);
  const wasConfirming = useRef(false);
  useEffect(() => {
    if (!confirming && wasConfirming.current) stopButton.current?.focus();
    wasConfirming.current = confirming;
  }, [confirming]);
  const last = run.answers[run.answers.length - 1];
  /** The questions this card has answered: their answers are not news. */
  const answered = useRef(new Set<string>());
  // The button just pressed goes away or is disabled, so focus stays on the
  // card instead of falling back to the top of the window.
  const card = useRef<HTMLElement>(null);
  const holdFocus = () => card.current?.focus();
  // The list of runs at work does not say which question is open; this does.
  const open = run.question?.action_id ?? null;
  useEffect(() => useAppStore.getState().keepWorkflowComment(run.id, open), [run.id, open]);

  const stop = async () => {
    holdFocus();
    setStopping(true);
    setError(null);
    setNotice(null);
    try {
      applyWorkflowRun(await stopWorkflowRun(run.id));
    } catch (err) {
      setError(t("card.stop_failed", { message: revealHidden(factoryErrorMessage(err)) }));
    } finally {
      setStopping(false);
      // The card keeps focus: Stop may be gone with the run's end.
      wasConfirming.current = false;
      setConfirming(false);
    }
  };

  return (
    <section
      ref={card}
      tabIndex={-1}
      className={styles.card}
      aria-label={t("card.label", { title })}
      data-testid="workflow-run-card"
      data-state={phase}
    >
      <header className={styles.header}>
        <AgentStatus state={asking.length > 0 ? "needs-you" : RUN_PHASE_GLYPH[phase]} decorative />
        <bdi className={styles.title}>{title}</bdi>
        <span className={styles.state} role="status">
          {runPhaseName(tRun, asking.length > 0 ? "needs_you" : phase)}
        </span>
      </header>
      <ol className={styles.strip} aria-label={t("card.steps")}>
        {steps.map((step) => {
          const words = `${step.name}: ${stepStatusName(tRun, step.status)}`;
          return (
            <li
              key={step.id}
              className={styles.tile}
              data-status={step.status}
              title={words}
              aria-label={words}
            >
              <Icon name={step.icon} size={14} />
            </li>
          );
        })}
      </ol>
      <p>{runSentence(words, run, definition, phase)}</p>
      {command && <CommandProblemDetail problem={command} answers={run.question?.answers.includes("retry")} />}
      {run.asks_before_push === true && (
        <p className={styles.muted}>{t("card.asks_before_push")}</p>
      )}
      {asking.map((sessionId) => {
        const agent = currentAgents(run).find((a) => a.chat_session_id === sessionId);
        return (
          <div key={sessionId} className={styles.actions}>
            <span>{t("card.bot_asks", { bot: agent ? revealHidden(botName(agent)) : "" })}</span>
            <Button
              size="sm"
              variant="primary"
              onClick={() => useAppStore.getState().selectSession(run.workspace_id, sessionId)}
            >
              {t("card.answer_bot")}
            </Button>
          </div>
        );
      })}
      {run.question && (
        <Question
          key={run.question.action_id}
          run={run}
          question={run.question}
          definition={definition}
          answered={answered.current}
          onSend={holdFocus}
          onNotice={setNotice}
        />
      )}
      {!run.question && last && run.ended_at === null && (
        <p className={styles.muted}>
          {t("card.last_answer", { answer: answerWord(t, last.answer, { definition, stepId: last.step }) })}
        </p>
      )}
      {notice && (!run.question || run.question.action_id === notice.actionId) && (
        <p className={styles.muted} role="status">
          {notice.text}
        </p>
      )}
      {unsent.map(([actionId, { text }]) => (
        <div key={actionId} className={styles.comment} data-testid="unsent-comment">
          <span className={styles.muted}>{t("card.not_sent")}</span>
          <pre className={styles.plan} tabIndex={0}>
            {revealHidden(text)}
          </pre>
          <div className={styles.actions}>
            <Button
              size="sm"
              variant="ghost"
              data-field="card.discard"
              onClick={() => {
                holdFocus();
                useAppStore.getState().setWorkflowComment(actionId, run.id, null);
              }}
            >
              {t("card.discard")}
            </Button>
          </div>
        </div>
      ))}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
      <div className={styles.actions}>
        <PullRequestButton pullRequest={run.pull_request} />
        <Button size="sm" data-field="card.open" onClick={() => openWorkflowRun(run.id)}>
          {t("card.open_run")}
        </Button>
        {run.ended_at === null &&
          (confirming ? (
            // The safe one is where Stop was, and has focus: a second press
            // or Enter keeps the workflow running.
            <>
              <Button size="sm" data-field="card.keep" autoFocus onClick={() => setConfirming(false)}>
                {t("card.keep_running")}
              </Button>
              <Button
                size="sm"
                variant="destructive"
                data-field="card.stop_confirm"
                disabled={stopping}
                onClick={() => void stop()}
              >
                {t("card.stop_confirm")}
              </Button>
            </>
          ) : (
            <Button
              ref={stopButton}
              size="sm"
              data-field="card.stop"
              icon={<Icon name="stop" size={14} />}
              onClick={() => setConfirming(true)}
            >
              {t("answers.stop")}
            </Button>
          ))}
      </div>
    </section>
  );
}

/** The question a run asks, with its answers. `stop` is the card's own Stop. */
function Question({
  run,
  question,
  definition,
  answered,
  onSend,
  onNotice,
}: {
  run: WorkflowRunDetail;
  question: WorkflowRunQuestion;
  definition: WorkflowDefinition;
  answered: Set<string>;
  onSend: () => void;
  onNotice: (notice: { actionId: string; text: string } | null) => void;
}) {
  const { t } = useTranslation("workflows");
  const { t: tCommon } = useTranslation("common");
  const comment = useAppStore((s) => s.workflowComments[question.action_id]?.text);
  const setComment = useAppStore((s) => s.setWorkflowComment);
  /** The answer that wants words first. */
  const [writing, setWriting] = useState<string | null>(null);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const visit = currentVisit(run);
  const shown = visit?.shown ?? null;
  const missing = (shown?.missing.length ?? 0) > 0;
  const hints = { definition, stepId: run.current_step, missing };
  const word = (answer: string) => answerWord(t, answer, hints);
  const answers = question.answers.filter((a) => a !== "stop");
  const found = run.combined?.findings.length ?? 0;

  const send = async (answer: string, text?: string) => {
    onSend();
    setSending(true);
    setError(null);
    onNotice(null);
    try {
      const after = await answerWorkflowRun(run.id, question.action_id, answer, text);
      applyWorkflowRun(after);
      const taken = after.answers.find((a) => a.action_id === question.action_id);
      if (taken && taken.answer !== answer && !answered.has(question.action_id)) {
        const text = t("card.answered_already", { answer: answerWord(t, taken.answer, hints) });
        onNotice({ actionId: question.action_id, text });
      } else if (!taken && after.question?.action_id !== question.action_id) {
        onNotice({ actionId: question.action_id, text: t("card.question_closed") });
      }
      if (taken?.answer === answer) answered.add(question.action_id);
      // Words that were not what got stored stay, to be copied.
      const stored = taken?.comment ?? undefined;
      if (taken?.answer === answer && (stored === undefined || stored === text)) {
        setComment(question.action_id, run.id, null);
      }
    } catch (err) {
      setError(t("card.answer_failed", { message: revealHidden(factoryErrorMessage(err)) }));
    } finally {
      setSending(false);
    }
  };

  return (
    <>
      {missing && <p className={styles.muted}>{t("card.checks_missing")}</p>}
      {found > 0 && <p>{t("card.found", { count: found })}</p>}
      {shown?.plan && (
        <details>
          <summary>{t("card.read_plan")}</summary>
          <pre className={styles.plan} tabIndex={0}>
            {revealHidden(shown.plan)}
          </pre>
        </details>
      )}
      {writing === null ? (
        <div className={styles.actions}>
          {answers.map((answer, i) => {
            const needsText = answerNeedsText(definition, run.current_step, answer);
            return (
              <Button
                key={answer}
                size="sm"
                variant={i === 0 ? "primary" : "secondary"}
                data-answer={answer}
                disabled={sending}
                onClick={() => (needsText ? setWriting(answer) : void send(answer))}
              >
                {word(answer)}
              </Button>
            );
          })}
        </div>
      ) : (
        <form
          className={styles.comment}
          onSubmit={(e) => {
            e.preventDefault();
            void send(writing, comment?.trim() || undefined);
          }}
        >
          <label htmlFor={`answer-${question.action_id}`}>{t("card.what_to_change")}</label>
          <textarea
            id={`answer-${question.action_id}`}
            rows={3}
            autoFocus
            maxLength={10_000}
            value={comment ?? ""}
            onChange={(e) => setComment(question.action_id, run.id, e.target.value)}
          />
          <div className={styles.actions}>
            <Button type="submit" size="sm" variant="primary" disabled={sending}>
              {word(writing)}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setWriting(null)}>
              {tCommon("cancel")}
            </Button>
          </div>
        </form>
      )}
      {error && (
        <p className={styles.error} role="alert">
          {error}
        </p>
      )}
    </>
  );
}
