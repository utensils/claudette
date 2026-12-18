import {
  AgentStatus,
  Button,
  FilterChip,
  FilterChipGroup,
  Icon,
  Mascot,
  SegmentedControl,
} from "../ui";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { PanelHeader } from "../shared/PanelHeader";
import { RightSidebarToggle } from "../shared/PanelToggles";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import type { ChatSession } from "../../types/chat";
import {
  type ScheduledTask,
  deleteScheduledRoutine,
  getChatSession,
  listChatSessions,
  pauseScheduledRoutine,
  resumeScheduledRoutine,
  runScheduledRoutine,
} from "../../services/tauri";
import {
  type StatusFilter,
  type TaskStatus,
  formatCountdown,
  liveSessionId,
  liveWorkspaceId,
  matchesFilter,
  summarize,
  taskStatus,
} from "./schedulerModel";
import { RunItem, SchedulerTaskRow } from "./SchedulerTaskRow";
import {
  type AgendaRow,
  type SchedulerView,
  addDays,
  attentionTasks,
  buildAgenda,
  layoutDay,
  layoutWeek,
  startOfDay,
  viewRange,
  weekDaysForWidth,
} from "./calendarModel";
import { type TaskContext, formatDay, formatRange, taskTitle } from "./calendarFormat";
import { useElementWidth, useMinuteNow, useScheduleCalendar } from "./useScheduleCalendar";
import { SchedulerWeekView } from "./SchedulerWeekView";
import { SchedulerDayView } from "./SchedulerDayView";
import { SchedulerAgenda } from "./SchedulerAgenda";
import styles from "./SchedulerPage.module.css";
import calStyles from "./SchedulerCalendar.module.css";

const STATUS_FILTERS: StatusFilter[] = ["all", "active", "paused", "attention"];
const VIEWS: SchedulerView[] = ["week", "day", "list"];
/** Below this page width the page opens on List. */
const LIST_FIRST_WIDTH = 760;

export function SchedulerPage() {
  const { t, i18n } = useTranslation("scheduler");
  const lang = i18n.language;
  const scheduledTasks = useAppStore((s) => s.scheduledTasks);
  const recentRuns = useAppStore((s) => s.recentScheduledRuns);
  const loadScheduledTasks = useAppStore((s) => s.loadScheduledTasks);
  const openModal = useAppStore((s) => s.openModal);
  const repositories = useAppStore((s) => s.repositories);
  const workspaces = useAppStore((s) => s.workspaces);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const sessionsByWorkspace = useAppStore((s) => s.sessionsByWorkspace);

  // 1s ticker for countdowns and progress bars.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const id = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(id);
  }, []);

  const [busyId, setBusyId] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<StatusFilter>("all");
  const [query, setQuery] = useState("");
  const [workspaceFilter, setWorkspaceFilter] = useState<string | null>(null);
  // View, range and selection are UI state: never persisted, so the page
  // opens on this week each time.
  const [view, setView] = useState<SchedulerView>(() =>
    typeof window !== "undefined" && window.innerWidth < LIST_FIRST_WIDTH ? "list" : "week",
  );
  const [anchor, setAnchor] = useState(() => startOfDay(Date.now()));
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const { ref: layoutRef, width: layoutWidth } = useElementWidth<HTMLDivElement>();
  const minuteNow = useMinuteNow();

  // The list is kept live by the global `scheduled-tasks-changed` listener;
  // this just guarantees fresh data when the page opens.
  useEffect(() => {
    void loadScheduledTasks();
  }, [loadScheduledTasks]);

  // Session names (including archived ones, which past runs may point at),
  // keyed by id. Kept page-local: pushing archived sessions into the store
  // would surface them as tabs.
  const [sessionInfo, setSessionInfo] = useState<Record<string, ChatSession>>({});
  const taskWorkspaceIds = useMemo(() => {
    const ids = new Set<string>();
    for (const task of scheduledTasks) {
      if (task.workspace_id) ids.add(task.workspace_id);
      if (task.last_run?.workspace_id) ids.add(task.last_run.workspace_id);
    }
    for (const run of recentRuns) {
      if (run.workspace_id) ids.add(run.workspace_id);
    }
    return [...ids].sort().join(",");
  }, [scheduledTasks, recentRuns]);
  useEffect(() => {
    if (!taskWorkspaceIds) return;
    let cancelled = false;
    for (const wsId of taskWorkspaceIds.split(",")) {
      listChatSessions(wsId, true)
        .then((list) => {
          if (cancelled) return;
          setSessionInfo((prev) => {
            const next = { ...prev };
            for (const session of list) next[session.id] = session;
            return next;
          });
        })
        .catch(() => {
          // Rows fall back to a short session id; not worth surfacing.
        });
    }
    return () => {
      cancelled = true;
    };
    // Re-read when runs change too: a new-session fire creates a session.
  }, [taskWorkspaceIds, recentRuns]);

  const sessionName = (_workspaceId: string, sessionId: string): string =>
    sessionInfo[sessionId]?.name || sessionId.slice(0, 8);

  const statusById = useMemo(() => {
    const isRunning = (task: ScheduledTask): boolean => {
      const wsId = liveWorkspaceId(task);
      const sid = liveSessionId(task);
      if (!wsId || !sid) return false;
      // Store sessions only: they receive live status updates (the slice
      // preloads every task workspace); `sessionInfo` is a one-shot snapshot.
      return (
        sessionsByWorkspace[wsId]?.find((s) => s.id === sid)?.agent_status ===
        "Running"
      );
    };
    return new Map<string, TaskStatus>(
      scheduledTasks.map((task) => [task.id, taskStatus(task, isRunning(task))]),
    );
  }, [scheduledTasks, sessionsByWorkspace]);
  const statusOf = useCallback(
    (task: ScheduledTask): TaskStatus => statusById.get(task.id) ?? "active",
    [statusById],
  );
  const summary = summarize(scheduledTasks, statusOf);

  const visible = scheduledTasks
    .filter((task) => matchesFilter(task, statusOf(task), filter, query, workspaceFilter))
    // Soonest first; unarmed tasks (no next fire) last. Plain comparison —
    // RFC3339 strings order lexically, and localeCompare would sort the
    // sentinel ahead of digits.
    .sort((a, b) => {
      const x = a.next_fire_at ?? "\uffff";
      const y = b.next_fire_at ?? "\uffff";
      return x < y ? -1 : x > y ? 1 : 0;
    });
  const loops = visible.filter((task) => task.kind === "cron" && task.recurring);
  const schedules = visible.filter((task) => !(task.kind === "cron" && task.recurring));
  const finished = scheduledTasks.filter((task) => statusOf(task) === "done");

  const workspaceNameById = (id: string): string => {
    const ws = workspaces.find((w) => w.id === id);
    return ws ? ws.branch_name || ws.name : id.slice(0, 8);
  };

  const workspaceLabel = (task: ScheduledTask): string => {
    if (task.create_new_workspace) {
      const repo = repositories.find((r) => r.id === task.repository_id);
      return repo ? repo.name : task.repository_id.slice(0, 8);
    }
    if (!task.workspace_id) return "—";
    return workspaceNameById(task.workspace_id);
  };

  const targetLabel = (task: ScheduledTask): string => {
    if (task.create_new_workspace) return t("target_new_workspace");
    if (task.create_new_session) return t("target_new_session");
    if (!task.chat_session_id) return "—";
    return sessionName(task.workspace_id ?? "", task.chat_session_id);
  };

  const backendLabel = (task: ScheduledTask): string | null => {
    if (!task.backend_id) return null;
    return agentBackends.find((b) => b.id === task.backend_id)?.label ?? task.backend_id;
  };

  const taskTitleById = (taskId: string): string => {
    const task = scheduledTasks.find((x) => x.id === taskId);
    return task ? taskTitle(task) : t("deleted_task");
  };

  const openSession = async (workspaceId: string, sessionId: string) => {
    setError(null);
    const store = useAppStore.getState();
    if (!store.workspaces.some((w) => w.id === workspaceId)) {
      setError(t("workspace_deleted"));
      return;
    }
    let session: ChatSession | undefined =
      store.sessionsByWorkspace[workspaceId]?.find((s) => s.id === sessionId) ??
      sessionInfo[sessionId];
    if (!session) {
      try {
        session = await getChatSession(sessionId);
      } catch (e) {
        setError(String(e));
        return;
      }
    }
    if (session.status === "Archived") {
      setError(t("session_archived"));
      return;
    }
    if (!store.sessionsByWorkspace[workspaceId]?.some((s) => s.id === sessionId)) {
      store.addChatSession(session);
    }
    store.selectWorkspace(workspaceId);
    store.selectSession(workspaceId, sessionId);
  };

  const editTask = useCallback(
    (task: ScheduledTask) => openModal("createScheduledTask", { editTask: task }),
    [openModal],
  );

  // Every action resyncs through the backend's change event; the explicit
  // reload in `finally` covers a dropped event.
  const act = async (task: ScheduledTask, fn: (id: string) => Promise<unknown>) => {
    setBusyId(task.id);
    setError(null);
    try {
      await fn(task.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusyId(null);
      void loadScheduledTasks();
    }
  };

  const clearFinished = async () => {
    setError(null);
    try {
      await Promise.all(finished.map((task) => deleteScheduledRoutine(task.id)));
    } catch (e) {
      setError(String(e));
    } finally {
      void loadScheduledTasks();
    }
  };

  const filterWorkspaces = workspaces.filter((w) =>
    scheduledTasks.some((task) => task.workspace_id === w.id),
  );
  const hasAny = scheduledTasks.length > 0;

  const renderRows = (tasks: ScheduledTask[]) => (
    <ul className={styles.list}>
      {tasks.map((task) => (
        <SchedulerTaskRow
          key={task.id}
          task={task}
          status={statusOf(task)}
          now={now}
          workspaceLabel={workspaceLabel(task)}
          workspaceNameById={workspaceNameById}
          targetLabel={targetLabel(task)}
          backendLabel={backendLabel(task)}
          busy={busyId === task.id}
          refreshKey={scheduledTasks}
          sessionName={sessionName}
          onOpenSession={(ws, sid) => void openSession(ws, sid)}
          onRun={(x) => void act(x, runScheduledRoutine)}
          onEdit={editTask}
          onPause={(x) => void act(x, pauseScheduledRoutine)}
          onResume={(x) => void act(x, resumeScheduledRoutine)}
          onDelete={(x) => void act(x, deleteScheduledRoutine)}
          t={t}
        />
      ))}
    </ul>
  );

  // ── Calendar ──────────────────────────────────────────────────
  const weekDays = weekDaysForWidth(layoutWidth);
  const dayCount = view === "day" ? 1 : weekDays;
  const anchorMs = anchor.getTime();
  const range = useMemo(() => viewRange(new Date(anchorMs), dayCount), [anchorMs, dayCount]);
  const { calendar, error: calendarError } = useScheduleCalendar(
    range.from,
    range.to,
    scheduledTasks,
    view !== "list",
  );
  const visibleIds = useMemo(
    () =>
      new Set(
        scheduledTasks
          .filter((task) => matchesFilter(task, statusOf(task), filter, query, workspaceFilter))
          .map((task) => task.id),
      ),
    [scheduledTasks, statusOf, filter, query, workspaceFilter],
  );
  const weekLayout = useMemo(
    () => layoutWeek(calendar, range.days, scheduledTasks, visibleIds, statusOf),
    [calendar, range, scheduledTasks, visibleIds, statusOf],
  );
  const dayLanes = useMemo(
    () => layoutDay(calendar, range.days[0], scheduledTasks, visibleIds),
    [calendar, range, scheduledTasks, visibleIds],
  );
  const narrow = layoutWidth > 0 && layoutWidth < 1100;
  // Narrow, the agenda sits above the calendar, so it keeps to five fires.
  const agenda = useMemo(
    () => buildAgenda(calendar, scheduledTasks, visibleIds, minuteNow, narrow ? 5 : undefined),
    [calendar, scheduledTasks, visibleIds, minuteNow, narrow],
  );
  const attention = useMemo(
    () => attentionTasks(scheduledTasks, visibleIds, statusOf),
    [scheduledTasks, visibleIds, statusOf],
  );
  const pausedTasks = useMemo(
    () => scheduledTasks.filter((task) => visibleIds.has(task.id) && statusOf(task) === "paused"),
    [scheduledTasks, visibleIds, statusOf],
  );
  const keyFor = useCallback(
    (row: AgendaRow, repeating: boolean) =>
      view === "day"
        ? `lane:${row.taskId}`
        : repeating
          ? `band:${row.taskId}`
          : `f:${row.taskId}:${row.atMs}`,
    [view],
  );
  const today = startOfDay(minuteNow).getTime();
  const showsPast = anchorMs < today;

  // Moving the range or switching view drops the open card.
  useEffect(() => {
    setSelectedKey(null);
  }, [anchorMs, dayCount, view]);

  const asleepWorkspaceIds = useMemo(
    () => new Set(workspaces.filter((w) => w.sleeping).map((w) => w.id)),
    [workspaces],
  );
  // "Next run" in a workspace's context menu opens a task here: show the week
  // of its next fire, then select that fire once the calendar has loaded.
  const focusTaskId = useAppStore((s) => s.schedulerFocusTaskId);
  const clearSchedulerFocus = useAppStore((s) => s.clearSchedulerFocus);
  const focusFireMs = useMemo(() => {
    const task = focusTaskId ? scheduledTasks.find((x) => x.id === focusTaskId) : undefined;
    return task?.next_fire_at ? Date.parse(task.next_fire_at) : Number.NaN;
  }, [focusTaskId, scheduledTasks]);
  useEffect(() => {
    if (!focusTaskId || Number.isNaN(focusFireMs)) return;
    setAnchor(startOfDay(focusFireMs));
  }, [focusTaskId, focusFireMs]);
  useEffect(() => {
    if (!focusTaskId) return;
    if (view === "list") {
      // The list has no fire to select; the page itself is the answer.
      clearSchedulerFocus();
      return;
    }
    if (!Number.isNaN(focusFireMs) && anchorMs !== startOfDay(focusFireMs).getTime()) return;
    const found = agenda.repeating.find((r) => r.taskId === focusTaskId)
      ? { row: agenda.repeating.find((r) => r.taskId === focusTaskId) as AgendaRow, repeating: true }
      : agenda.groups
          .flatMap((g) => g.rows)
          .map((row) => ({ row, repeating: false }))
          .find((x) => x.row.taskId === focusTaskId);
    if (found) {
      setSelectedKey(keyFor(found.row, found.repeating));
      clearSchedulerFocus();
    } else if (calendar !== null || Number.isNaN(focusFireMs)) {
      // The fire is outside the loaded range, or the task has none: the
      // page still opened; nothing to select.
      clearSchedulerFocus();
    }
  }, [focusTaskId, focusFireMs, anchorMs, view, agenda, calendar, keyFor, clearSchedulerFocus]);

  const taskById = useMemo(() => new Map(scheduledTasks.map((x) => [x.id, x])), [scheduledTasks]);
  const ctx: TaskContext = useMemo(
    () => ({
      byId: taskById,
      statusOf,
      workspaceLabel,
      targetLabel,
      backendLabel,
      sessionName,
      asleepWorkspaceIds,
      busyId,
      onOpenSession: (ws, sid) => void openSession(ws, sid),
      onRun: (x) => void act(x, runScheduledRoutine),
      onEdit: editTask,
      onPause: (x) => void act(x, pauseScheduledRoutine),
      onResume: (x) => void act(x, resumeScheduledRoutine),
      onDelete: (x) => void act(x, deleteScheduledRoutine),
      t,
      lang,
    }),
    // The label and action helpers close over these; they are rebuilt each
    // render but only change meaning when these do.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [taskById, statusOf, repositories, workspaces, sessionInfo, agentBackends, asleepWorkspaceIds, busyId, editTask, t, lang],
  );

  const shift = (dir: -1 | 1) => setAnchor((a) => addDays(a, dir * dayCount));
  const rangeLabel =
    dayCount === 1
      ? formatDay(range.days[0], lang)
      : formatRange(range.days[0], range.days[range.days.length - 1], lang);

  const filterCount = (f: StatusFilter): number =>
    scheduledTasks.filter((task) => matchesFilter(task, statusOf(task), f, "", workspaceFilter))
      .length;

  return (
    <div className={styles.page}>
      <PanelHeader
        left={<span className={styles.title}>{t("title")}</span>}
        right={<RightSidebarToggle />}
      />
      <BoundedScrollPane className={styles.body}>
        <div className={styles.summary}>
          <span className={styles.stat}>
            {summary.running > 0 ? (
              <AgentStatus state="running" decorative />
            ) : (
              <Icon name="activity" size={14} />
            )}
            <b>{summary.running}</b> {t("summary_running")}
          </span>
          <span className={styles.stat}>
            <Icon name="repeat" size={14} />
            <b>{summary.looping}</b> {t("summary_looping")}
          </span>
          <span className={styles.stat}>
            <Icon name="schedule" size={14} />
            <b>{summary.scheduled}</b> {t("summary_scheduled")}
          </span>
          {summary.attention > 0 && (
            <button
              type="button"
              className={`${styles.stat} ${styles.statWarn}`}
              onClick={() => setFilter("attention")}
            >
              <Icon name="warning" size={14} />
              <b>{summary.attention}</b> {t("summary_attention")}
            </button>
          )}
          <span className={styles.nextUp}>
            {summary.nextUp ? (
              <>
                {t("summary_next_label")} <b>{taskTitle(summary.nextUp)}</b>{" "}
                <span className={styles.nextUpTime}>
                  {t("in_time", { time: formatCountdown(summary.nextUp.next_fire_at, now) })}
                </span>
              </>
            ) : (
              <span className={styles.faint}>{t("summary_nothing_armed")}</span>
            )}
          </span>
          <span className={styles.summaryActions}>
            <Button
              variant="ghost"
              size="sm"
              className={styles.iconOnly}
              onClick={() => void loadScheduledTasks()}
              title={t("refresh")}
              aria-label={t("refresh")}
            >
              <Icon name="refresh" size={14} />
            </Button>
            <Button
              variant="primary"
              size="sm"
              icon={<Icon name="add" size={14} />}
              onClick={() => openModal("createScheduledTask")}
            >
              {t("new_btn")}
            </Button>
          </span>
        </div>

        <div className={styles.toolbar}>
          <SegmentedControl
            size="sm"
            aria-label={t("view_label")}
            value={view}
            onChange={setView}
            options={VIEWS.map((v) => ({ value: v, label: t(`view_${v}`) }))}
          />
          {view !== "list" && (
            <div className={styles.dateNav}>
              <Button
                variant="ghost"
                size="sm"
                className={styles.iconOnly}
                aria-label={t("nav_prev")}
                title={t("nav_prev")}
                onClick={() => shift(-1)}
              >
                <Icon name="chevron-left" size={14} />
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={anchorMs === today}
                onClick={() => setAnchor(startOfDay(Date.now()))}
              >
                {t("nav_today")}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                className={styles.iconOnly}
                aria-label={t("nav_next")}
                title={t("nav_next")}
                onClick={() => shift(1)}
              >
                <Icon name="chevron-right" size={14} />
              </Button>
              <span className={styles.rangeLabel}>{rangeLabel}</span>
            </div>
          )}
          <div className={styles.toolbarRight}>
            <FilterChipGroup aria-label={t("filter_label")}>
              {STATUS_FILTERS.map((f) => (
                <FilterChip
                  key={f}
                  selected={filter === f}
                  onSelect={() => setFilter(f)}
                  count={filterCount(f)}
                >
                  {t(`filter_${f}`)}
                </FilterChip>
              ))}
            </FilterChipGroup>
            {filterWorkspaces.length > 1 && (
              <select
                className={styles.select}
                value={workspaceFilter ?? ""}
                onChange={(e) => setWorkspaceFilter(e.target.value || null)}
                aria-label={t("filter_workspace")}
              >
                <option value="">{t("filter_all_workspaces")}</option>
                {filterWorkspaces.map((w) => (
                  <option key={w.id} value={w.id}>
                    {w.branch_name}
                  </option>
                ))}
              </select>
            )}
            <label className={styles.search}>
              <Icon name="search" size={14} />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t("search_placeholder")}
                aria-label={t("search_placeholder")}
              />
            </label>
            {finished.length > 0 && (
              <Button
                variant="ghost"
                size="sm"
                icon={<Icon name="clear" size={14} />}
                onClick={() => void clearFinished()}
                title={t("clear_finished_title")}
              >
                {t("clear_finished", { n: finished.length })}
              </Button>
            )}
          </div>
        </div>

        {error && <div className={styles.error}>{error}</div>}
        {calendarError && view !== "list" && (
          <div className={styles.error}>{t("calendar_error", { error: calendarError })}</div>
        )}

        <div ref={layoutRef}>
          {view !== "list" && !hasAny && (
            <div className={styles.emptyState}>
              <Mascot pose="idle" size={64} />
              <b>{t("empty_title")}</b>
              <p>
                {t("empty_body_before")} <code className={styles.kbd}>{t("empty_example")}</code>{" "}
                {t("empty_body_after")}
              </p>
            </div>
          )}

          {view !== "list" && hasAny && (
            <div
              className={`${calStyles.layout} ${narrow ? calStyles.layoutNarrow : ""}`}
              onClick={(e) => {
                const target = e.target as Element;
                if (!target.closest("button, [role=dialog], a, input, select")) setSelectedKey(null);
              }}
            >
              {view === "week" ? (
                <SchedulerWeekView
                  layout={weekLayout}
                  now={minuteNow}
                  ctx={ctx}
                  selectedKey={selectedKey}
                  onSelect={setSelectedKey}
                  showsPast={showsPast}
                />
              ) : (
                <SchedulerDayView
                  lanes={dayLanes}
                  day={range.days[0]}
                  now={minuteNow}
                  ctx={ctx}
                  selectedKey={selectedKey}
                  onSelect={setSelectedKey}
                />
              )}
              <SchedulerAgenda
                agenda={agenda}
                attention={attention}
                paused={pausedTasks}
                days={dayCount}
                now={minuteNow}
                ctx={ctx}
                keyFor={keyFor}
                selectedKey={selectedKey}
                onSelect={setSelectedKey}
              />
            </div>
          )}

          {view === "list" && (
            <>
              <section className={styles.section}>
                <div className={styles.sectionHeader}>
                  <Icon name="repeat" size={14} />
                  <span>{t("loops_heading")}</span>
                  <span className={styles.count}>{loops.length}</span>
                </div>
                {loops.length === 0 ? (
                  <p className={styles.empty}>{hasAny ? t("filtered_empty") : t("loops_empty")}</p>
                ) : (
                  renderRows(loops)
                )}
              </section>

              <section className={styles.section}>
                <div className={styles.sectionHeader}>
                  <Icon name="schedule" size={14} />
                  <span>{t("schedules_heading")}</span>
                  <span className={styles.count}>{schedules.length}</span>
                </div>
                {schedules.length === 0 ? (
                  <p className={styles.empty}>
                    {hasAny ? t("filtered_empty") : t("schedules_empty")}
                  </p>
                ) : (
                  renderRows(schedules)
                )}
              </section>

              <section className={styles.section}>
                <div className={styles.sectionHeader}>
                  <Icon name="history" size={14} />
                  <span>{t("activity_heading")}</span>
                  <span className={styles.count}>{recentRuns.length}</span>
                </div>
                {recentRuns.length === 0 ? (
                  <p className={styles.empty}>{t("activity_empty")}</p>
                ) : (
                  <ul className={styles.runList}>
                    {recentRuns.map((run) => {
                      const task = scheduledTasks.find((x) => x.id === run.task_id);
                      const runWsId = run.workspace_id ?? task?.workspace_id ?? "";
                      return (
                        <RunItem
                          key={run.id}
                          run={run}
                          workspaceId={runWsId}
                          workspaceLabel={
                            task?.create_new_workspace && run.workspace_id
                              ? workspaceNameById(run.workspace_id)
                              : undefined
                          }
                          now={now}
                          title={taskTitleById(run.task_id)}
                          sessionName={sessionName}
                          onOpenSession={(ws, sid) => void openSession(ws, sid)}
                          t={t}
                        />
                      );
                    })}
                  </ul>
                )}
              </section>
            </>
          )}
        </div>
      </BoundedScrollPane>
    </div>
  );
}
