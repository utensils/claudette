import { useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { nudgeFactoryRun, resumeFactoryRun, stopFactoryRun } from "../../../services/tauri";
import { factoryErrorMessage } from "../../../utils/factoryError";
import { formatDuration } from "../shared/duration";
import type { CardAction, ExceptionLine, StallSentence } from "./cardModel";
import { openRunSession } from "./openSession";
import styles from "./Board.module.css";

/** The words of a stall's cause. */
export function stallText(t: TFunction<"factory">, locale: string, sentence: StallSentence): string {
  switch (sentence.cause) {
    case "no_run":
      return t(`card.stall.no_run.${sentence.reason}`);
    case "run_silent":
      return t("card.stall.run_silent", { duration: formatDuration(sentence.seconds * 1000, t, locale) });
    case "waiting_on_lease":
      if (!sentence.path) return t("card.stall.lease_unknown");
      return sentence.holder
        ? t("card.stall.lease_held", { path: sentence.path, task: sentence.holder })
        : t("card.stall.lease", { path: sentence.path });
    case "waiting_on_owner":
      return sentence.question
        ? t("card.question", { question: sentence.question })
        : t("card.stall.waiting_on_owner");
    case "waiting_on_lead":
      return t("card.stall.waiting_on_lead");
  }
}

interface CardExceptionProps {
  factoryId: string | undefined;
  taskTitle: string;
  line: ExceptionLine;
  /** Opens the task drawer, the fallback for "Answer" with no session to open. */
  onOpenTask: () => void;
}

/**
 * A stall or question line: the cause, and the first suggested action as a
 * link-button that runs the existing command. A command that refuses (a
 * nudge for a run that cannot be steered, a resume with nothing to resume)
 * shows the refusal here, under the line.
 */
export function CardException({ factoryId, taskTitle, line, onOpenTask }: CardExceptionProps) {
  const { t, i18n } = useTranslation("factory");
  const [busy, setBusy] = useState(false);
  // `busy` only disables the button after a render; a fast second click can land before it.
  const inFlight = useRef(false);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  // A different cause is a different problem: what the last action said about
  // the old one no longer applies.
  const cause = line.kind === "stall" ? `stall:${line.sentence.cause}` : line.kind;
  const [seenCause, setSeenCause] = useState(cause);
  if (seenCause !== cause) {
    setSeenCause(cause);
    setNote(null);
    setError(null);
  }

  const text =
    line.kind === "stall"
      ? stallText(t, i18n.language, line.sentence)
      : line.kind === "question"
        ? t("card.question", { question: line.summary })
        : line.kind === "reviewers_changes"
          ? t("card.reviewers_changes")
          : t("card.stalled");
  const ask =
    line.kind === "question" || (line.kind === "stall" && line.sentence.cause === "waiting_on_owner");
  const action = line.kind === "stall" || line.kind === "question" ? line.action : null;

  const run = async (act: CardAction) => {
    setError(null);
    setNote(null);
    if (act.kind === "open_session") return openRunSession(act.workspaceId, act.sessionId);
    if (act.kind === "open_task") return onOpenTask();
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    try {
      if (act.kind === "nudge") {
        const result = await nudgeFactoryRun(act.runId);
        setNote(result.sent ? t("card.action.nudged") : t("card.action.already_nudged"));
      } else if (act.kind === "stop") {
        await stopFactoryRun(act.runId);
      } else {
        await resumeFactoryRun(act.runId);
      }
      if (factoryId) await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  };

  return (
    <div className={styles.exception} data-tone={ask ? "ask" : "warn"} data-testid="card-exception">
      <p className={styles.exceptionLine}>
        <span>{text}</span>
        {action && (
          <>
            {" · "}
            <button
              type="button"
              className={styles.linkAction}
              disabled={busy}
              onClick={() => void run(action)}
              aria-label={t(`card.action_aria.${action.label}`, { title: taskTitle })}
            >
              {t(`card.action.${action.label}`)}
            </button>
          </>
        )}
      </p>
      {note && <p className={styles.exceptionNote}>{note}</p>}
      {error && (
        <p className={styles.inlineError} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
