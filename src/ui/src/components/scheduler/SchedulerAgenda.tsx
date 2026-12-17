import { memo } from "react";
import type { ScheduledTask } from "../../services/tauri";
import { AgentStatus, Button, Icon } from "../ui";
import { type Agenda, type AgendaRow, startOfDay } from "./calendarModel";
import { type TaskContext, formatDay, formatTime, taskTitle } from "./calendarFormat";
import { formatCountdown, wakesToRun } from "./schedulerModel";
import { statusLabel } from "./SchedulerTaskRow";
import styles from "./SchedulerCalendar.module.css";

export interface SchedulerAgendaProps {
  agenda: Agenda;
  attention: ScheduledTask[];
  paused: ScheduledTask[];
  days: number;
  now: number;
  ctx: TaskContext;
  /** Selection key the row maps to in the current view. */
  keyFor: (row: AgendaRow, repeating: boolean) => string;
  selectedKey: string | null;
  onSelect: (key: string | null) => void;
}

/** "Up next": what needs attention, then the next fires by day. */
export const SchedulerAgenda = memo(function SchedulerAgenda({
  agenda,
  attention,
  paused,
  days,
  now,
  ctx,
  keyFor,
  selectedKey,
  onSelect,
}: SchedulerAgendaProps) {
  const { t, lang } = ctx;
  const today = startOfDay(now).getTime();
  const empty = agenda.repeating.length === 0 && agenda.groups.length === 0;

  const row = (r: AgendaRow, repeating: boolean) => {
    const task = ctx.byId.get(r.taskId);
    if (!task) return null;
    const key = keyFor(r, repeating);
    const running = ctx.statusOf(task) === "running";
    const sub = repeating
      ? r.more > 0
        ? t("agenda_more", { count: r.more })
        : (task.human_schedule ?? task.cron_expr ?? "")
      : `${ctx.workspaceLabel(task)} · ${ctx.targetLabel(task)}`;
    const soon = r.atMs - now < 24 * 60 * 60 * 1000;
    const wakes = wakesToRun(task, ctx.asleepWorkspaceIds);
    return (
      <button
        key={r.key}
        type="button"
        className={`${styles.agendaRow} ${selectedKey === key ? styles.agendaRowSelected : ""}`}
        onClick={(e) => {
          e.currentTarget.focus();
          onSelect(selectedKey === key ? null : key);
        }}
      >
        <span className={`${styles.agendaTime} ${running ? styles.agendaTimeRunning : ""}`}>
          {formatTime(r.atMs, lang)}
        </span>
        {running ? (
          <AgentStatus state="running" />
        ) : (
          <Icon name={task.kind === "cron" && task.recurring ? "repeat" : "schedule"} size={14} />
        )}
        <span className={styles.laneText}>
          <span className={styles.laneName}>{taskTitle(task)}</span>
          <span className={styles.laneSub}>{sub}</span>
        </span>
        {wakes ? (
          <span className={styles.agendaWakes} data-testid="agenda-wakes-to-run">
            <Icon name="sleep" size={14} />
            {t("agenda_wakes_to_run")}
          </span>
        ) : (
          <span className={styles.agendaWhen}>
            {soon ? formatCountdown(new Date(r.atMs).toISOString(), now) : ""}
          </span>
        )}
      </button>
    );
  };

  return (
    <aside className={styles.agenda} aria-label={t("agenda_heading")}>
      {attention.length > 0 && (
        <div className={styles.attention}>
          <div className={styles.attentionHead}>
            <Icon name="warning" size={14} />
            <span>{t("attention_heading")}</span>
            <span className={styles.attentionCount}>{attention.length}</span>
          </div>
          {attention.map((task) => (
            <div key={task.id} className={styles.attentionItem}>
              <span className={styles.laneText}>
                <span className={styles.laneName}>{taskTitle(task)}</span>
                <span className={styles.laneSub} title={task.last_error ?? undefined}>
                  {statusLabel(task, ctx.statusOf(task), t)}
                  {task.last_error ? ` · ${task.last_error}` : ""}
                </span>
              </span>
              <span className={styles.attentionActions}>
                <Button
                  size="sm"
                  disabled={ctx.busyId === task.id}
                  onClick={() => ctx.onRun(task)}
                  icon={<Icon name="play" size={14} />}
                >
                  {t("run_now")}
                </Button>
                {!task.enabled && (
                  <button type="button" className={styles.link} onClick={() => ctx.onResume(task)}>
                    {t("resume")}
                  </button>
                )}
                {task.last_run?.chat_session_id &&
                  (task.last_run.workspace_id ?? task.workspace_id) && (
                    <button
                      type="button"
                      className={styles.link}
                      onClick={() =>
                        ctx.onOpenSession(
                          (task.last_run?.workspace_id ?? task.workspace_id) as string,
                          task.last_run?.chat_session_id as string,
                        )
                      }
                    >
                      {t("open_session")}
                    </button>
                  )}
              </span>
            </div>
          ))}
        </div>
      )}

      <div className={styles.agendaHead}>
        <span>{t("agenda_heading")}</span>
        <span className={styles.agendaHeadMeta}>{t("agenda_range", { count: days })}</span>
      </div>
      {empty && <p className={styles.agendaEmpty}>{t("agenda_empty")}</p>}
      {agenda.repeating.length > 0 && (
        <>
          <div className={styles.agendaDay}>{t("agenda_repeating")}</div>
          {agenda.repeating.map((r) => row(r, true))}
        </>
      )}
      {agenda.groups.map((g) => (
        <div key={g.day.getTime()}>
          <div className={styles.agendaDay}>
            {g.day.getTime() === today ? t("today_badge") : formatDay(g.day, lang)}
          </div>
          {g.rows.map((r) => row(r, false))}
        </div>
      ))}
      {paused.map((task) => (
        <div key={task.id} className={styles.agendaFoot}>
          <Icon name="pause" size={14} />
          <span className={styles.agendaFootName}>{t("agenda_paused", { title: taskTitle(task) })}</span>
          <button
            type="button"
            className={styles.link}
            disabled={ctx.busyId === task.id}
            onClick={() => ctx.onResume(task)}
          >
            {t("resume")}
          </button>
        </div>
      ))}
    </aside>
  );
});
