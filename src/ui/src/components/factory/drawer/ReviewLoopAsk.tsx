import { useRef, useState } from "react";
import { answerFactoryReviewLoop } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { ReviewLoopAnswer, ReviewRoundDetail } from "../../../types/factory";
import { AgentStatus, Button } from "../../ui";
import { startingLoop } from "./loopDefaults";
import { askModel } from "./roundsModel";
import { LoopOverrideModal } from "./LoopOverrideModal";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

interface ReviewLoopAskProps {
  factoryId: string;
  taskId: string;
  taskTitle: string;
  /** The round the loop waits on you for. */
  waiting: ReviewRoundDetail;
  /** Every round, for the cost of the rounds. */
  rounds: readonly ReviewRoundDetail[];
  /** After an answer or a loop change went through: read the data again. */
  onChanged: () => void;
}

const ANSWER_KEY: Record<ReviewLoopAnswer, string> = {
  run_round: "ask.run_round",
  accept: "ask.accept",
  take_over: "ask.take_over",
};

/**
 * What the owner is asked when a review loop stops: the open findings, the
 * numbers that say whether looping still pays, the lead's take, and one
 * button per answer the backend offers. An answer goes through the loop's
 * own command, never the generic owner-action "done" (which refuses it).
 * Each extra round is its own click; the card comes back after the next
 * round. A refusal is shown on the card.
 */
export function ReviewLoopAsk({ factoryId, taskId, taskTitle, waiting, rounds, onChanged }: ReviewLoopAskProps) {
  const { t, td, usd } = useDrawerFormat();
  const model = askModel(waiting, rounds);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState(false);
  const [answered, setAnswered] = useState(false);
  const locked = busy || answered;
  // Set at once, so a double click sends one command before the buttons render disabled.
  const inFlight = useRef(false);

  const answer = async (choice: ReviewLoopAnswer) => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      await answerFactoryReviewLoop(factoryId, taskId, choice);
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      // Answered: stay locked until the reread replaces this round (below), so a
      // second click cannot be refused with `review_loop_not_waiting`.
      setAnswered(true);
      onChanged();
    } catch (err) {
      setError(factoryErrorMessage(err));
      inFlight.current = false;
    } finally {
      setBusy(false);
    }
  };

  const reason = model.reason;
  let reasonText: string | null = null;
  if (reason?.kind === "round_cap") reasonText = t("ask.reason_round_cap", { rounds: reason.rounds });
  else if (reason?.kind === "no_reports") reasonText = t("ask.reason_no_reports", { rounds: reason.rounds });
  else if (reason?.kind === "growth")
    reasonText = t("ask.reason_growth", { rules: reason.rules.map((r) => td(`ask.rule_${r}`)).join(", ") });

  const n = model.numbers;
  const title = t("ask.title", {
    title: taskTitle,
    rounds: t("ask.rounds_done", { count: model.rounds }),
    left: t("ask.blocking_left", { count: model.blockingLeft }),
  });

  return (
    <section className={styles.ask} aria-label={t("ask.aria")} data-review-loop-ask={taskId}>
      <div className={styles.askHead}>
        <AgentStatus state="needs-you" decorative />
        <span>{title}</span>
      </div>
      {reasonText && <p className={styles.note}>{reasonText}</p>}
      {model.open.map((f) => (
        <div key={f.id} className={`${styles.askFinding} ${styles.mono}`} data-finding={f.id}>
          {[f.priority, f.location, f.scenario].filter(Boolean).join(" · ")}
        </div>
      ))}
      {n && (
        <div className={`${styles.numbers} ${styles.mono}`}>
          <span>{t("ask.original")}</span>
          <span>{t("ask.lines", { count: n.original })}</span>
          <span>{t("ask.fixes")}</span>
          <span>{t("ask.lines", { count: n.fixes })}</span>
          <span>{t("ask.on_fix_code")}</span>
          <span>{t("ask.of", { n: n.onFixCode, total: n.blocking })}</span>
          <span>{t("ask.cost")}</span>
          <span>{usd(n.cost)}</span>
        </div>
      )}
      {model.leadTake && <p className={styles.note}>{t("ask.lead_take", { text: model.leadTake })}</p>}
      <div className={styles.askActions}>
        {model.options.map((choice, i) => (
          <Button
            key={choice}
            size="sm"
            variant={i === 0 ? "primary" : "secondary"}
            disabled={locked}
            onClick={() => void answer(choice)}
          >
            {td(ANSWER_KEY[choice], { round: model.nextRound })}
          </Button>
        ))}
        <Button size="sm" variant="secondary" disabled={locked} onClick={() => setEditing(true)}>
          {t("ask.change_loop")}
        </Button>
      </div>
      {error && (
        <p className={styles.errorText} role="alert">
          {error}
        </p>
      )}
      {editing && (
        <LoopOverrideModal
          factoryId={factoryId}
          taskId={taskId}
          initial={waiting.review_loop ?? startingLoop()}
          overridden={waiting.overridden === true}
          onClose={() => setEditing(false)}
          onSaved={onChanged}
        />
      )}
    </section>
  );
}
