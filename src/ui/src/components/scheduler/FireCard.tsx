import { type CSSProperties, useEffect, useRef, useState } from "react";
import type { ScheduledTask } from "../../services/tauri";
import { AgentStatus, Button, Icon } from "../ui";
import { type TaskContext, formatDayTime, taskTitle } from "./calendarFormat";
import { canEdit, canResume, formatAgo, formatCountdown, needsAttention } from "./schedulerModel";
import { statusLabel } from "./SchedulerTaskRow";
import styles from "./SchedulerCalendar.module.css";

export interface FireCardProps {
  task: ScheduledTask;
  /** The fire this card is about, or `null` for a loop as a whole. */
  atMs: number | null;
  /** Set for a fire that already happened. */
  result?: "ok" | "failed";
  now: number;
  ctx: TaskContext;
  style?: CSSProperties;
  className?: string;
  onClose: () => void;
}

/** A task's details and actions, opened from a chip, band, lane or agenda
 *  row. Escape closes it and returns focus to what opened it. */
export function FireCard({ task, atMs, result, now, ctx, style, className, onClose }: FireCardProps) {
  const { t, lang } = ctx;
  const status = ctx.statusOf(task);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const busy = ctx.busyId === task.id;

  useEffect(() => {
    // Openers focus themselves on click (WebKit doesn't focus a clicked
    // button), so this is the chip, band, lane or row that opened us.
    const opener = document.activeElement as HTMLElement | null;
    const node = ref.current;
    node?.focus({ preventScroll: true });
    return () => {
      // Return focus only if it was still with this card. When another
      // opener was clicked, focus already moved there; leave it.
      const active = document.activeElement;
      const lost = !active || active === document.body || (node?.contains(active) ?? false);
      if (lost && opener?.isConnected) opener.focus({ preventScroll: true });
    };
  }, []);

  const loop = task.kind === "cron" && task.recurring;
  const when = atMs ?? (task.next_fire_at ? Date.parse(task.next_fire_at) : null);
  const backend = ctx.backendLabel(task);
  const lastRun = task.last_run;
  const lastRunWorkspaceId = lastRun?.workspace_id ?? task.workspace_id;

  return (
    <div
      ref={ref}
      className={`${styles.card} ${className ?? ""}`}
      style={style}
      role="dialog"
      tabIndex={-1}
      aria-label={taskTitle(task)}
      onClick={(e) => e.stopPropagation()}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.stopPropagation();
          onClose();
        }
      }}
    >
      <div className={styles.cardHead}>
        {status === "running" ? (
          <AgentStatus state="running" decorative />
        ) : (
          <Icon name={loop ? "repeat" : "schedule"} size={14} />
        )}
        <span className={styles.cardTitle}>{taskTitle(task)}</span>
        <span className={`${styles.pill} ${needsAttention(status) ? styles.pillWarn : ""}`}>
          {statusLabel(task, status, t)}
        </span>
        <Button variant="ghost" size="sm" aria-label={t("card_close")} title={t("card_close")} onClick={onClose}>
          <Icon name="close" size={14} />
        </Button>
      </div>
      {task.name && <p className={styles.prompt}>{task.prompt}</p>}
      <dl className={styles.facts} style={task.name ? undefined : { marginTop: 10 }}>
        {when !== null && !Number.isNaN(when) && (
          <>
            <dt>{result ? t("card_fired") : t("card_fires")}</dt>
            <dd>
              {result === "ok" && (
                <span className={styles.ok}>
                  <Icon name="check" size={12} />
                </span>
              )}
              {result === "failed" && (
                <span className={styles.bad}>
                  <Icon name="close" size={12} />
                </span>
              )}
              <span>{formatDayTime(when, lang)}</span>
              {!result && when > now && (
                <span className={`${styles.mono} ${styles.dim}`}>
                  {t("in_time", { time: formatCountdown(new Date(when).toISOString(), now) })}
                </span>
              )}
            </dd>
          </>
        )}
        <dt>{t("card_schedule")}</dt>
        <dd>
          {task.kind === "cron" ? (
            <>
              {task.human_schedule && task.human_schedule !== task.cron_expr && (
                <span>{task.human_schedule}</span>
              )}
              <span className={`${styles.mono} ${styles.dim}`}>{task.cron_expr}</span>
            </>
          ) : (
            <span>{t("mode_one_shot")}</span>
          )}
        </dd>
        <dt>{t("card_runs_in")}</dt>
        <dd>
          {ctx.workspaceLabel(task)} · {ctx.targetLabel(task)}
        </dd>
        {(backend || task.model) && (
          <>
            <dt>{t("card_backend")}</dt>
            <dd className={styles.mono}>{[backend, task.model].filter(Boolean).join(" · ")}</dd>
          </>
        )}
        <dt>{t("card_last_run")}</dt>
        <dd>
          {lastRun ? (
            <>
              <span className={lastRun.error ? styles.bad : styles.ok}>
                <Icon name={lastRun.error ? "close" : "check"} size={12} />
              </span>
              <span>{t("ago", { time: formatAgo(lastRun.fired_at, now) })}</span>
              {lastRun.chat_session_id && lastRunWorkspaceId && (
                <button
                  type="button"
                  className={styles.link}
                  onClick={() => ctx.onOpenSession(lastRunWorkspaceId, lastRun.chat_session_id as string)}
                >
                  {t("open_session")}
                </button>
              )}
            </>
          ) : (
            <span className={styles.dim}>{t("history_empty")}</span>
          )}
        </dd>
        {lastRun?.error && (
          <>
            <dt />
            <dd className={styles.warnText}>{lastRun.error}</dd>
          </>
        )}
      </dl>
      <div className={styles.cardActions}>
        <Button size="sm" disabled={busy} onClick={() => ctx.onRun(task)} icon={<Icon name="play" size={14} />}>
          {t("run_now")}
        </Button>
        {canEdit(task) && (
          <Button
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => {
              onClose();
              ctx.onEdit(task);
            }}
            icon={<Icon name="edit" size={14} />}
          >
            {t("edit")}
          </Button>
        )}
        {task.enabled ? (
          <Button
            variant="ghost"
            size="sm"
            disabled={busy}
            onClick={() => ctx.onPause(task)}
            icon={<Icon name="pause" size={14} />}
          >
            {t("pause")}
          </Button>
        ) : canResume(task) ? (
          <Button variant="ghost" size="sm" disabled={busy} onClick={() => ctx.onResume(task)}>
            {t("resume")}
          </Button>
        ) : null}
        <span className={styles.cardActionsEnd}>
          <Button
            variant={confirmDelete ? "destructive" : "ghost"}
            size="sm"
            disabled={busy}
            onClick={() => {
              if (!confirmDelete) {
                setConfirmDelete(true);
                return;
              }
              onClose();
              ctx.onDelete(task);
            }}
            onBlur={() => setConfirmDelete(false)}
            icon={<Icon name="delete" size={14} />}
          >
            {confirmDelete ? t("delete_confirm") : t("delete")}
          </Button>
        </span>
      </div>
    </div>
  );
}
