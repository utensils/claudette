import { useRef, useState } from "react";
import { openUrl, stopFactoryRun } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import { factoryErrorMessage } from "../../../utils/factoryError";
import type { FactoryTask, RunSummary, TaskStory } from "../../../types/factory";
import { Button, Icon } from "../../ui";
import { openSession } from "../overview/overviewActions";
import { parseTime } from "../tracks/tracksModel";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

interface DrawerMetaProps {
  factoryId: string;
  task: FactoryTask;
  story: TaskStory | null;
  /** The snapshot's active runs of this task. */
  activeRuns: readonly RunSummary[];
  /** The task's newest review round, when a loop applies. */
  reviewRound: number | null;
  now: number;
  /** Shown beside the buttons: Edit task for a backlog task. */
  onEdit: (() => void) | null;
  onChanged: () => void;
}

/**
 * The line under the title and the buttons: where the task stands (stage, and
 * the review round), risk, the PR, what it cost and how long it has taken;
 * Open PR, Open session (the active run's; the review session in review),
 * Edit task (backlog only) and Stop (asks first).
 */
export function DrawerMeta({ factoryId, task, story, activeRuns, reviewRound, now, onEdit, onChanged }: DrawerMetaProps) {
  const { t, tf, tfd, usd, dur } = useDrawerFormat();
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inFlight = useRef(false);

  const session = activeRuns.find((r) => r.chat_session_id || r.workspace_id) ?? null;
  const inReview = session ? session.role_kind === "review" || session.role_kind === "merge_review" : false;
  const cost = story && story.cost_usd > 0 ? story.cost_usd : null;
  const startedAt = parseTime(story?.entries[0]?.at) ?? parseTime(task.created_at);
  const endedAt = task.stage === "done" ? (parseTime(task.updated_at) ?? now) : now;
  const elapsed = startedAt != null && endedAt > startedAt ? dur((endedAt - startedAt) / 1000) : null;

  const stop = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    try {
      for (const run of activeRuns) await stopFactoryRun(run.id);
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onChanged();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      inFlight.current = false;
      setBusy(false);
      setConfirming(false);
    }
  };

  const open = () => {
    if (!session || !openSession(session.workspace_id, session.chat_session_id)) setError(t("header.no_session"));
  };

  return (
    <div className={styles.head} data-section="header">
      <div className={styles.meta}>
        <span className={styles.metaItem}>
          {tfd(`stage.${task.stage}`)}
          {reviewRound != null && task.stage === "in_review" && ` · ${t("header.round", { round: reviewRound })}`}
        </span>
        <span className={`${styles.metaItem} ${task.risk === "risky" ? styles.risky : ""}`}>
          {task.risk === "risky" && <Icon name="warning" size={14} />}
          {tfd(`risk.${task.risk}`)}
        </span>
        {task.blocked_reason && (
          <span className={`${styles.metaItem} ${styles.blocked}`}>
            {tf("card.blocked")}: {task.blocked_reason}
          </span>
        )}
        {task.pr_url && task.pr_number != null && (
          <span className={`${styles.metaItem} ${styles.mono}`}>{tf("card.pr", { number: task.pr_number })}</span>
        )}
        {cost != null && <span className={`${styles.metaItem} ${styles.mono}`}>{usd(cost)}</span>}
        {elapsed && <span className={`${styles.metaItem} ${styles.mono}`}>{elapsed}</span>}
      </div>
      <div className={styles.buttons}>
        {task.pr_url && (
          <Button size="sm" onClick={() => void openUrl(task.pr_url as string).catch(() => {})}>
            {t("header.open_pr")}
          </Button>
        )}
        {session && (
          <Button size="sm" onClick={open}>
            {t(inReview ? "header.open_review_session" : "header.open_session")}
          </Button>
        )}
        {onEdit && (
          <Button size="sm" onClick={onEdit}>
            {tf("drawer.edit")}
          </Button>
        )}
        {activeRuns.length > 0 &&
          (confirming ? (
            <span className={styles.confirm} role="group" aria-label={t("header.stop_confirm")}>
              <span>{t("header.stop_confirm")}</span>
              <Button size="sm" variant="destructive" disabled={busy} onClick={() => void stop()}>
                {t("header.stop_yes")}
              </Button>
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => setConfirming(false)}>
                {tf("common.cancel")}
              </Button>
            </span>
          ) : (
            <Button size="sm" disabled={busy} onClick={() => setConfirming(true)}>
              {t("header.stop")}
            </Button>
          ))}
      </div>
      {error && (
        <p className={styles.errorText} role="alert">
          {error}
        </p>
      )}
    </div>
  );
}
