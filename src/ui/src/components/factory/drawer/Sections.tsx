import { useState } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  AcceptanceItem,
  CostLine,
  FactoryEvent,
  FactoryRun,
  FactoryTask,
  ReviewLoop,
  ReviewRoundDetail,
} from "../../../types/factory";
import { Button, Icon } from "../../ui";
import { startingLoop } from "./loopDefaults";
import { Meter } from "../shared/Meter";
import { LoopOverrideModal } from "./LoopOverrideModal";
import { liveReport, type LiveReport } from "./roundsModel";
import { ReviewRoundsTable } from "./ReviewRoundsTable";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

/**
 * The task's acceptance bullets as a checklist. With the story, each is met or
 * not (unmet ones are muted with an empty box) and the heading counts them;
 * without it (an older backend, or a read that failed) the bullets are listed
 * as they were, with no count. Hidden when there are none.
 */
export function AcceptanceSection({ task, items }: { task: FactoryTask; items: readonly AcceptanceItem[] | null }) {
  const { t } = useDrawerFormat();
  const list = items && items.length > 0 ? items : null;
  if (!list && task.acceptance.length === 0) return null;
  const met = list ? list.filter((i) => i.met).length : 0;
  return (
    <section className={styles.section} aria-label={t("acceptance.title_plain")} data-section="acceptance">
      <h4 className={styles.sectionTitle}>
        {list ? t("acceptance.title", { met, total: list.length }) : t("acceptance.title_plain")}
      </h4>
      <ul className={styles.checklist}>
        {list
          ? list.map((item, i) => (
              <li
                key={i}
                className={`${styles.criterion} ${item.met ? "" : styles.criterionUnmet}`}
                data-met={item.met}
              >
                {item.met ? (
                  <span className={styles.tick}>
                    <Icon name="check" size={14} />
                  </span>
                ) : (
                  <span className={styles.box} aria-hidden="true" />
                )}
                <span>
                  <span className={styles.srOnly}>{t(item.met ? "acceptance.met" : "acceptance.unmet")} </span>
                  {item.text}
                </span>
              </li>
            ))
          : task.acceptance.map((text, i) => (
              <li key={i} className={styles.criterion}>
                <span className={styles.box} aria-hidden="true" />
                <span>{text}</span>
              </li>
            ))}
      </ul>
    </section>
  );
}

/** Where the money went: one bar per run (a review round is one line). Hidden when nothing is priced. */
export function CostSection({ lines }: { lines: readonly CostLine[] }) {
  const { t, usd } = useDrawerFormat();
  if (lines.length === 0) return null;
  const max = Math.max(...lines.map((l) => l.usd), 0);
  return (
    <section className={styles.section} aria-label={t("cost.title")} data-section="cost">
      <h4 className={styles.sectionTitle}>{t("cost.title")}</h4>
      <ul className={styles.costs}>
        {lines.map((line, i) => (
          <li key={`${line.label}-${i}`} className={styles.costRow}>
            <span className={styles.mono}>{line.label}</span>
            <Meter value={line.usd} max={max} label={t("cost.bar_aria", { label: line.label })} />
            <span className={`${styles.mono} ${styles.costAmount}`}>{usd(line.usd)}</span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/**
 * The task's own loop as its newest override note says (`undefined`: there is
 * none; `null`: it was cleared). The rounds say so too once there are any;
 * before the first round the note is the only record.
 */
export function overrideFromEvents(events: readonly FactoryEvent[]): ReviewLoop | null | undefined {
  for (let i = events.length - 1; i >= 0; i--) {
    const data = events[i].data;
    if (!data || typeof data !== "object" || Array.isArray(data)) continue;
    const d = data as { event?: unknown; review_loop?: unknown };
    if (d.event !== "review_loop_override") continue;
    const loop = d.review_loop;
    if (loop && typeof loop === "object" && !Array.isArray(loop)) return { ...startingLoop(), ...(loop as Partial<ReviewLoop>) };
    return null;
  }
  return undefined;
}

interface ReviewSectionProps {
  factoryId: string;
  task: FactoryTask;
  events: readonly FactoryEvent[];
  runs: readonly FactoryRun[];
  rounds: readonly ReviewRoundDetail[];
  roundsError: string | null;
  onChanged: () => void;
}

/**
 * The review loop for this task: the rounds table when there are records, and
 * the loop in force (the recipe's, or this task's own) with "Change the loop
 * for this task", which opens the loop editor in a modal.
 */
export function ReviewSection({ factoryId, task, events, runs, rounds, roundsError, onChanged }: ReviewSectionProps) {
  const { t } = useDrawerFormat();
  const [editing, setEditing] = useState(false);
  const recipeLoop = useAppStore(
    (s) => s.factories.find((f) => f.id === factoryId)?.recipe.roles.find((r) => r.kind === "review")?.review_loop,
  );
  const latest = rounds.length > 0 ? rounds[rounds.length - 1] : null;
  const noted = overrideFromEvents(events);
  const overridden = latest ? latest.overridden === true : noted != null;
  const inForce = latest?.review_loop ?? noted ?? recipeLoop ?? startingLoop();
  // Reviewers still out have no verdict on the round; their finished runs do.
  const live = new Map<string, LiveReport>();
  for (const round of rounds) {
    if (round.resolved) continue;
    for (const rv of round.reviewers) {
      const run = rv.run_id ? runs.find((r) => r.id === rv.run_id) : undefined;
      const report = run?.status === "completed" ? liveReport(run.report) : null;
      if (rv.run_id && report) live.set(rv.run_id, report);
    }
  }
  return (
    <section className={styles.section} aria-label={t("rounds.title")} data-section="review">
      <h4 className={styles.sectionTitle}>{t("rounds.title")}</h4>
      {roundsError && (
        <p className={styles.errorText} role="alert">
          {t("rounds.error", { message: roundsError })}
        </p>
      )}
      {rounds.length > 0 && <ReviewRoundsTable rounds={rounds} live={live} />}
      <div className={styles.loopRow}>
        {latest?.rounds_allowed != null && latest.rounds_counted != null && (
          <span className={styles.mono}>
            {t("rounds.of_allowed", { counted: latest.rounds_counted, allowed: latest.rounds_allowed })}
          </span>
        )}
        {overridden && <span className={styles.chip}>{t("loop.overridden")}</span>}
        <Button size="sm" onClick={() => setEditing(true)}>
          {t("loop.change_for_task")}
        </Button>
      </div>
      {editing && (
        <LoopOverrideModal
          factoryId={factoryId}
          taskId={task.id}
          initial={inForce}
          overridden={overridden}
          canClear={overridden || (rounds.length === 0 && noted === undefined)}
          onClose={() => setEditing(false)}
          onSaved={onChanged}
        />
      )}
    </section>
  );
}
