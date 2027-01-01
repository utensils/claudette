import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { answerWorkflowRun } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";
import type { WorkflowRunDetail, WorkflowRunQuestion } from "../../../types/workflowRuns";
import { factoryErrorCode, factoryErrorMessage } from "../../../utils/factoryError";
import { revealHidden } from "../../../utils/revealInvisible";
import { Button } from "../../ui";
import { answerNeedsText, answerWord } from "./answerWords";
import { CommandProblemDetail } from "./CommandProblemDetail";
import { commandProblem, commandVisit, failedText, isCommandStep } from "./commandText";
import { PlainText } from "./PlainText";
import { draftKey, problemText, stepTitle, visitText } from "./runModel";
import { StatusMark } from "./VisitEntry";
import styles from "./Run.module.css";

const MAX_COMMENT_CHARS = 10_000;

/** The order the buttons stand in; a workflow's own answers come before Stop. */
const ORDER = ["approve", "accept", "one_more", "retry", "revise", "request_changes"];
const rank = (answer: string) => (answer === "stop" ? 100 : ORDER.includes(answer) ? ORDER.indexOf(answer) : 50);

export interface RunQuestionProps {
  run: WorkflowRunDetail;
  question: WorkflowRunQuestion;
  definition: WorkflowDefinition | undefined;
  onRun: (run: WorkflowRunDetail) => void;
  /** The question this page is answering now. */
  onSending: (actionId: string) => void;
  /** That is over; `taken` when this page's answer closed the question. */
  onSettled: (actionId: string, taken: boolean) => void;
  nameOf: (handle: string) => string;
}

/** What the run asks, what to judge it by, and the answers. Mount per
 *  question. */
export function RunQuestion({ run, question, definition, onRun, onSending, onSettled, nameOf }: RunQuestionProps) {
  const { t } = useTranslation("workflowRun");
  const { t: tw } = useTranslation("workflows");
  const { t: tc } = useTranslation("common");
  const heading = useId();
  const field = useId();
  const key = draftKey(run.id, question.action_id);
  const draft = useAppStore((s) => s.workflowsRunDrafts[key]);
  const setDraft = useAppStore((s) => s.setWorkflowsRunDraft);
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const step = run.current_step;
  const visit = [...run.history].reverse().find((v) => v.step === step && v.finished_at === null);
  const shown = visit?.shown ?? null;
  const missing = (shown?.missing.length ?? 0) > 0;
  const hints = { definition, stepId: step, missing };
  const answers = [...question.answers].sort((a, b) => rank(a) - rank(b) || a.localeCompare(b));
  const writing = draft && answers.includes(draft.answer) ? draft : null;
  const command = commandProblem({ t, tw }, definition, run, question.problem);
  // Also asked about a command that did run, and failed.
  const about = question.problem?.step;
  const failed =
    about !== undefined && isCommandStep(definition, about)
      ? failedText({ t, tw }, stepTitle(definition, about), commandVisit(run, about)?.command)
      : null;

  // Cancel takes its button away: focus goes back to the answer it was for.
  const form = useRef<HTMLElement>(null);
  const returnTo = useRef<string | null>(null);
  useEffect(() => {
    if (writing || returnTo.current === null) return;
    form.current?.querySelector<HTMLElement>(`[data-answer="${CSS.escape(returnTo.current)}"]`)?.focus();
    returnTo.current = null;
  });

  const send = async (answer: string, comment?: string) => {
    if (comment !== undefined && [...comment.trim()].length > MAX_COMMENT_CHARS) {
      setError(t("comment_too_long"));
      return;
    }
    setSending(true);
    setError(null);
    // Said before the call: the run's update can arrive before it returns.
    onSending(question.action_id);
    try {
      const next = await answerWorkflowRun(run.id, question.action_id, answer, comment);
      const taken = next.answers.find((a) => a.action_id === question.action_id);
      // A question answered elsewhere comes back as it is, without an error.
      if (taken && taken.answer === answer && (taken.comment ?? "") === (comment?.trim() ?? "")) {
        setDraft(key, null);
        onSettled(question.action_id, true);
      } else {
        onSettled(question.action_id, false);
      }
      onRun(next);
    } catch (err) {
      onSettled(question.action_id, false);
      const code = factoryErrorCode(err);
      setError(
        code === "comment_too_long"
          ? t("comment_too_long")
          : code === "workspace_unavailable"
            ? t("wake_failed", { message: factoryErrorMessage(err) })
            : t("answer_failed", { message: factoryErrorMessage(err) }),
      );
    } finally {
      setSending(false);
    }
  };

  return (
    <section ref={form} className={styles.question} aria-labelledby={heading} data-testid="run-question">
      <h2 id={heading} className={styles.sectionTitle}>
        {t("needs_you_title")}
      </h2>
      {failed && <p className={styles.note}>{failed}</p>}
      {question.problem && (
        <p className={styles.note}>{command?.what ?? problemText(t, question.problem, nameOf)}</p>
      )}
      {command && <CommandProblemDetail problem={command} answers={answers.includes("retry")} />}
      {shown?.plan && (
        <>
          <h3 className={styles.label}>{t("plan")}</h3>
          <PlainText text={shown.plan} label={t("plan")} />
        </>
      )}
      {shown && shown.results.length > 0 && (
        <>
          <h3 className={styles.label}>{t("results")}</h3>
          <ul className={styles.results}>
            {shown.results.map((result) => {
              const from = run.history.find((v) => v.visit === result.visit && v.kind === "step");
              return (
                <li key={result.step}>
                  {from && <StatusMark status={from.status} />}
                  <span>{stepTitle(definition, result.step)}</span>
                  <span className={styles.note}>
                    {from ? visitText({ t, tw }, run, definition, from) : revealHidden(result.outcome)}
                  </span>
                </li>
              );
            })}
          </ul>
        </>
      )}
      {shown && shown.missing.length > 0 && (
        <p className={styles.warning}>
          {t("missing_results", { steps: shown.missing.map((id) => stepTitle(definition, id)).join(", ") })}
        </p>
      )}
      {!writing && (
        <div className={styles.answers}>
          {answers.map((answer, i) => (
            <Button
              key={answer}
              size="sm"
              variant={i === 0 && answer !== "stop" ? "primary" : "secondary"}
              data-answer={answer}
              disabled={sending}
              aria-expanded={answerNeedsText(definition, step, answer) ? false : undefined}
              onClick={() => {
                if (!answerNeedsText(definition, step, answer)) return void send(answer);
                setError(null);
                setDraft(key, { answer, text: draft?.text ?? "" });
              }}
            >
              {answerWord(tw, answer, hints)}
            </Button>
          ))}
        </div>
      )}
      {writing && (
        <form
          className={styles.commentForm}
          onSubmit={(e) => {
            e.preventDefault();
            void send(writing.answer, writing.text);
          }}
        >
          <label htmlFor={field} className={styles.label}>
            {t("comment_label", { answer: answerWord(tw, writing.answer, hints) })}
          </label>
          <textarea
            id={field}
            className={styles.comment}
            rows={4}
            autoFocus
            value={writing.text}
            onChange={(e) => setDraft(key, { answer: writing.answer, text: e.target.value })}
          />
          <div className={styles.answers}>
            <Button size="sm" variant="primary" type="submit" disabled={sending}>
              {t("send")}
            </Button>
            <Button size="sm" variant="ghost" disabled={sending} onClick={() => {
                returnTo.current = writing.answer;
                setDraft(key, { answer: "", text: writing.text });
              }}
            >
              {tc("cancel")}
            </Button>
          </div>
        </form>
      )}
      {error && (
        <p role="alert" className={styles.error}>
          {error}
        </p>
      )}
    </section>
  );
}
