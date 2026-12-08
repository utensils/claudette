import type { DragEvent, KeyboardEvent, Ref } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import { openUrl } from "../../services/tauri";
import type { RunSummary, TaskStage, TaskSummary } from "../../types/factory";
import { ApprovalControls } from "./ApprovalControls";
import { agentLabel, formatAge } from "./factoryModel";
import styles from "./FactoryView.module.css";

/** Backlog-only reordering: drag handlers and the move buttons. */
export interface CardReorder {
  index: number;
  count: number;
  dragging: boolean;
  dropBefore: boolean;
  onMove: (delta: -1 | 1) => void;
  onDragStart: (e: DragEvent<HTMLElement>) => void;
  onDragOver: (e: DragEvent<HTMLElement>) => void;
  onDrop: (e: DragEvent<HTMLElement>) => void;
  onDragEnd: () => void;
}

interface TaskCardProps {
  task: TaskSummary;
  stage: TaskStage;
  runs: RunSummary[];
  /** Last change to the task, a stand-in for "time in this stage". */
  updatedAt: string | null;
  backends: readonly { id: string; label: string }[];
  now: number;
  /** Present only for backlog cards. */
  reorder?: CardReorder;
  titleRef?: Ref<HTMLButtonElement>;
  onOpen: () => void;
  onSelectRun: (run: RunSummary) => void;
  /** Needed for Approve / Request changes on a task awaiting approval. */
  factoryId?: string;
}

export function TaskCard({
  task,
  stage,
  runs,
  updatedAt,
  backends,
  now,
  reorder,
  titleRef,
  onOpen,
  onSelectRun,
  factoryId,
}: TaskCardProps) {
  const { t, i18n } = useTranslation("factory");
  const age = updatedAt ? formatAge(updatedAt, now, i18n.language) : null;

  // Alt+Up / Alt+Down moves a backlog card, the keyboard twin of dragging.
  const onTitleKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!reorder || !e.altKey) return;
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      reorder.onMove(e.key === "ArrowUp" ? -1 : 1);
    }
  };

  const className = [
    styles.card,
    reorder && styles.cardDraggable,
    reorder?.dragging && styles.cardDragging,
    reorder?.dropBefore && styles.cardDropBefore,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <li
      className={className}
      data-task-id={task.id}
      data-stage={stage}
      draggable={reorder ? true : undefined}
      onDragStart={reorder?.onDragStart}
      onDragOver={reorder?.onDragOver}
      onDrop={reorder?.onDrop}
      onDragEnd={reorder?.onDragEnd}
    >
      <button
        type="button"
        ref={titleRef}
        className={styles.cardTitle}
        onClick={onOpen}
        onKeyDown={onTitleKey}
        aria-haspopup="dialog"
        aria-keyshortcuts={reorder ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
      >
        {task.title}
      </button>

      {(task.blocked || task.risk === "risky" || task.stalled || task.fix_rounds > 0 || task.latest_review_verdict) && (
        <div className={styles.markers}>
          {task.blocked && (
            <span className={`${styles.marker} ${styles.marker_blocked}`}>{t("card.blocked")}</span>
          )}
          {task.risk === "risky" && (
            <span className={`${styles.marker} ${styles.marker_risky}`}>{t("risk.risky")}</span>
          )}
          {task.stalled && (
            <span className={`${styles.marker} ${styles.marker_stalled}`}>{t("card.stalled")}</span>
          )}
          {task.fix_rounds > 0 && (
            <span className={styles.marker}>{t("card.fix_rounds", { count: task.fix_rounds })}</span>
          )}
          {task.latest_review_verdict && (
            <span
              className={`${styles.marker} ${
                task.latest_review_verdict === "approve" ? styles.marker_approve : styles.marker_changes
              }`}
            >
              {t(`verdict.${task.latest_review_verdict}`)}
            </span>
          )}
        </div>
      )}
      {task.blocked && task.blocked_reason && (
        <p className={styles.blockedReason}>{task.blocked_reason}</p>
      )}
      {factoryId && (task.pending_approval_action_id != null || !!task.changes_requested) && (
        <ApprovalControls
          factoryId={factoryId}
          taskId={task.id}
          taskTitle={task.title}
          actionId={task.pending_approval_action_id ?? null}
          changesRequested={task.changes_requested}
        />
      )}

      {runs.length > 0 && (
        <div className={styles.chips}>
          {runs.map((run) => {
            const label = agentLabel(run.backend_id, run.model, backends, t("card.default_agent"));
            const body = (
              <>
                <span className={styles.runChipLabel}>
                  {t(`role_kind.${run.role_kind}`)} · {label}
                </span>
                <span className={styles[`runStatus_${run.status}`]}>{t(`run_chip.${run.status}`)}</span>
              </>
            );
            return run.workspace_id ? (
              <button
                key={run.id}
                type="button"
                className={styles.runChip}
                onClick={() => onSelectRun(run)}
                title={t("card.open_run", { role: t(`role_kind.${run.role_kind}`) })}
              >
                {body}
              </button>
            ) : (
              <span key={run.id} className={styles.runChip}>
                {body}
              </span>
            );
          })}
        </div>
      )}

      <div className={styles.meta}>
        {task.pr_url && task.pr_number != null && (
          <button
            type="button"
            className={styles.linkBtn}
            onClick={() => void openUrl(task.pr_url as string).catch(() => {})}
            title={task.pr_url}
          >
            {t("card.pr", { number: task.pr_number })}
          </button>
        )}
        {age && <span>{t("card.age", { age })}</span>}
        {reorder && (
          <span className={styles.reorder}>
            <button
              type="button"
              className={styles.iconBtn}
              disabled={reorder.index === 0}
              onClick={() => reorder.onMove(-1)}
              aria-label={t("card.move_up", { title: task.title })}
            >
              <Icon name="chevron-up" size={12} />
            </button>
            <button
              type="button"
              className={styles.iconBtn}
              disabled={reorder.index === reorder.count - 1}
              onClick={() => reorder.onMove(1)}
              aria-label={t("card.move_down", { title: task.title })}
            >
              <Icon name="chevron-down" size={12} />
            </button>
          </span>
        )}
      </div>
    </li>
  );
}
