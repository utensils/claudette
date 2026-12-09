import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { reorderFactoryBacklog } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { FactoryTask, RunSummary, StageColumn, TaskSummary } from "../../types/factory";
import { BOARD_PANEL_ID } from "./FactoryHeader";
import { NewTaskForm } from "./NewTaskForm";
import { NeedsYouLink } from "./overview/NeedsYouLink";
import { TaskCard, type CardReorder } from "./TaskCard";
import { TaskDrawer } from "./TaskDrawer";
import { NO_CARD_DATA, cardDataByTask, columnWorkers } from "./board/cardModel";
import { openRunSession } from "./board/openSession";
import { useBoardOverview } from "./board/useBoardOverview";
import { AgentStatus } from "../ui";
import { activeRunsForTask, moveBefore, moveByOne, orderedColumns, sameOrder, totalTasks } from "./factoryModel";
import styles from "./FactoryView.module.css";
import board from "./board/Board.module.css";

const NO_TASKS: FactoryTask[] = [];

/** The board of one factory: owner actions, five read-only stage columns, the drawer. */
export function FactoryBoard({ factoryId }: { factoryId: string }) {
  const { t } = useTranslation("factory");
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const factory = useAppStore((s) => s.factories.find((f) => f.id === factoryId));
  const statusError = useAppStore((s) => s.statusErrors[factoryId]);
  const loadError = useAppStore((s) => s.factoryErrors[factoryId]);
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const backends = useAppStore((s) => s.agentBackends);

  const [openTaskId, setOpenTaskId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [doneExpanded, setDoneExpanded] = useState(false);
  const [reorderError, setReorderError] = useState<string | null>(null);
  // Backlog order shown while a reorder is in flight, so the card does not
  // snap back before the command returns.
  const [optimisticOrder, setOptimisticOrder] = useState<string[] | null>(null);
  const [draggingId, setDraggingId] = useState<string | null>(null);
  const [dropBeforeId, setDropBeforeId] = useState<string | null | undefined>(undefined);
  const titleRefs = useRef(new Map<string, HTMLButtonElement | null>());
  const lastOpenedRef = useRef<string | null>(null);
  const reorderingRef = useRef(false);

  const refresh = useCallback(() => {
    const s = useAppStore.getState();
    // Startup skips archived factories, so their rows load when opened.
    if (!(factoryId in s.tasksByFactory)) void s.loadFactory(factoryId);
    void s.loadFactoryStatus(factoryId);
    void s.loadFactoryUsage(factoryId);
  }, [factoryId]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // A task another tab asked to open (a title on the Overview).
  const requestedTaskId = useAppStore((s) => s.requestedTaskByFactory[factoryId]);
  useEffect(() => {
    if (!requestedTaskId) return;
    lastOpenedRef.current = requestedTaskId;
    setOpenTaskId(requestedTaskId);
    useAppStore.getState().clearRequestedTask(factoryId);
  }, [factoryId, requestedTaskId]);

  const taskById = useMemo(() => new Map(tasks.map((x) => [x.id, x])), [tasks]);
  const overview = useBoardOverview(factoryId, snapshot);
  const deliveryMode = overview?.delivery_mode ?? snapshot?.delivery_mode ?? factory?.delivery_mode ?? "per_task_pr";
  const cardData = useMemo(() => cardDataByTask(overview), [overview]);
  const titleById = useMemo(
    () => new Map((snapshot?.stages ?? []).flatMap((c) => c.tasks.map((x) => [x.id, x.title] as const))),
    [snapshot],
  );
  const titleOf = useCallback((id: string) => titleById.get(id) ?? taskById.get(id)?.title ?? null, [titleById, taskById]);
  const openTask = openTaskId ? (taskById.get(openTaskId) ?? null) : null;
  const now = Date.now();

  const closeDrawer = () => {
    const id = lastOpenedRef.current;
    setOpenTaskId(null);
    if (id) queueMicrotask(() => titleRefs.current.get(id)?.focus());
  };

  const selectRun = (run: RunSummary) => {
    if (!run.workspace_id) return;
    openRunSession(run.workspace_id, run.chat_session_id);
  };

  if (!snapshot) {
    const error = statusError ?? loadError;
    return (
      <div className={styles.boardPane} id={BOARD_PANEL_ID} role="tabpanel" aria-labelledby="factory-tab-board">
        <div className={styles.boardScroll}>
          {error ? (
            <div className={styles.errorBox} role="alert">
              <span>{t("board.load_error", { message: error })}</span>
              <button type="button" className={styles.btn} onClick={() => {
                void useAppStore.getState().loadFactory(factoryId);
                refresh();
              }}>
                {t("board.retry")}
              </button>
            </div>
          ) : (
            <p className={styles.notice} role="status">
              {t("loading")}
            </p>
          )}
        </div>
      </div>
    );
  }

  const columns = orderedColumns(snapshot);
  const backlogIds = (columns.find((c) => c.stage === "backlog")?.tasks ?? []).map((x) => x.id);
  const backlogOrder = optimisticOrder ?? backlogIds;
  const error = statusError ?? loadError;

  const commitOrder = async (next: string[]) => {
    if (sameOrder(next, backlogIds) || reorderingRef.current) return;
    reorderingRef.current = true;
    setOptimisticOrder(next);
    setReorderError(null);
    try {
      await reorderFactoryBacklog(factoryId, next);
      await useAppStore.getState().loadFactoryStatus(factoryId);
    } catch (err) {
      setReorderError(factoryErrorMessage(err));
    } finally {
      reorderingRef.current = false;
      setOptimisticOrder(null);
    }
  };

  const reorderFor = (id: string, index: number): CardReorder => ({
    index,
    count: backlogOrder.length,
    dragging: draggingId === id,
    dropBefore: draggingId !== null && dropBeforeId === id && draggingId !== id,
    onMove: (delta) => {
      const next = moveByOne(backlogOrder, id, delta);
      void commitOrder(next).then(() =>
        queueMicrotask(() => titleRefs.current.get(id)?.focus()),
      );
    },
    onDragStart: (e: DragEvent<HTMLElement>) => {
      setDraggingId(id);
      if (e.dataTransfer) {
        e.dataTransfer.effectAllowed = "move";
        e.dataTransfer.setData("text/plain", id);
      }
    },
    onDragOver: (e: DragEvent<HTMLElement>) => {
      if (draggingId === null) return;
      e.preventDefault();
      // The list's own handler means "drop at the end"; a card is a closer target.
      e.stopPropagation();
      setDropBeforeId(id);
    },
    onDrop: (e: DragEvent<HTMLElement>) => {
      if (draggingId === null) return;
      e.preventDefault();
      e.stopPropagation();
      const next = moveBefore(backlogOrder, draggingId, id);
      setDraggingId(null);
      setDropBeforeId(undefined);
      void commitOrder(next);
    },
    onDragEnd: () => {
      setDraggingId(null);
      setDropBeforeId(undefined);
    },
  });

  const dropAtEnd = (e: DragEvent<HTMLElement>) => {
    if (draggingId === null) return;
    e.preventDefault();
    const next = moveBefore(backlogOrder, draggingId, null);
    setDraggingId(null);
    setDropBeforeId(undefined);
    void commitOrder(next);
  };

  const renderCard = (column: StageColumn, task: TaskSummary, index: number) => (
    <TaskCard
      key={task.id}
      task={task}
      stage={column.stage}
      runs={activeRunsForTask(snapshot, task.id)}
      data={cardData.get(task.id) ?? NO_CARD_DATA}
      updatedAt={taskById.get(task.id)?.updated_at ?? null}
      backends={backends}
      now={now}
      titleOf={titleOf}
      reorder={column.stage === "backlog" ? reorderFor(task.id, index) : undefined}
      titleRef={(el) => {
        titleRefs.current.set(task.id, el);
      }}
      onOpen={() => {
        lastOpenedRef.current = task.id;
        setOpenTaskId(task.id);
      }}
      onSelectRun={selectRun}
      factoryId={factoryId}
      factoryStatus={snapshot.status}
      deliveryMode={deliveryMode}
    />
  );

  const renderColumn = (column: StageColumn) => {
    const isBacklog = column.stage === "backlog";
    const isDone = column.stage === "done";
    const byId = new Map(column.tasks.map((x) => [x.id, x]));
    const visible = isBacklog
      ? backlogOrder.flatMap((id) => (byId.has(id) ? [byId.get(id)!] : []))
      : column.tasks;
    const headingId = `factory-col-${column.stage}`;
    const workers = columnWorkers(
      column.tasks.map((x) => x.id),
      snapshot.active_runs,
    );
    const showWorkers = workers > 0 && (column.stage === "in_flight" || column.stage === "in_review" || column.stage === "awaiting_approval");
    return (
      <section key={column.stage} className={board.column} aria-labelledby={headingId} data-stage={column.stage}>
        <div className={board.columnHead}>
          <h3 id={headingId} className={board.columnTitle}>
            {column.stage === "awaiting_approval" ? t("column.awaiting_approval") : t(`stage.${column.stage}`)}
          </h3>
          <span className={board.count} aria-label={t("board.count_aria", { count: column.total })}>
            {column.total}
          </span>
          {showWorkers && <span className={board.workers}>{t("column.workers", { count: workers })}</span>}
          {isBacklog && !adding && snapshot.status !== "archived" && snapshot.status !== "completed" && (
            <button
              type="button"
              className={`${styles.btn} ${board.columnAction}`}
              onClick={() => setAdding(true)}
            >
              {t("board.new_task")}
            </button>
          )}
        </div>
        {isBacklog && adding && (
          <NewTaskForm factoryId={factoryId} onClose={() => setAdding(false)} />
        )}
        {isDone && !doneExpanded ? (
          <ul className={board.doneList} aria-label={t("column.done_list_aria")}>
            {visible.map((task) => (
              <li key={task.id} className={board.doneRow} data-task-id={task.id} data-stage="done">
                <AgentStatus state="done" />
                <button
                  type="button"
                  className={board.doneTitle}
                  ref={(el) => {
                    titleRefs.current.set(task.id, el);
                  }}
                  onClick={() => {
                    lastOpenedRef.current = task.id;
                    setOpenTaskId(task.id);
                  }}
                  aria-haspopup="dialog"
                >
                  {task.title}
                </button>
              </li>
            ))}
          </ul>
        ) : (
          <ul
            className={board.cards}
            onDragOver={isBacklog && draggingId !== null ? (e) => {
              e.preventDefault();
              setDropBeforeId(null);
            } : undefined}
            onDrop={isBacklog ? dropAtEnd : undefined}
          >
            {visible.map((task, index) => renderCard(column, task, index))}
          </ul>
        )}
        {isDone && visible.length > 0 && (
          <button
            type="button"
            className={board.doneToggle}
            aria-expanded={doneExpanded}
            onClick={() => setDoneExpanded((v) => !v)}
          >
            {doneExpanded ? t("column.done_show_fewer") : t("column.done_show_all")}
          </button>
        )}
        {column.tasks.length < column.total && (
          <p className={board.columnNote}>
            {t("board.showing", { shown: column.tasks.length, total: column.total })}
          </p>
        )}
      </section>
    );
  };

  return (
    <div className={styles.boardPane} id={BOARD_PANEL_ID} role="tabpanel" aria-labelledby="factory-tab-board">
      <div className={styles.boardScroll}>
        {error && (
          <div className={styles.errorBox} role="alert">
            <span>{t("board.load_error", { message: error })}</span>
            <button type="button" className={styles.btn} onClick={() => {
              void useAppStore.getState().loadFactory(factoryId);
              refresh();
            }}>
              {t("board.retry")}
            </button>
          </div>
        )}
        {reorderError && (
          <p className={styles.inlineError} role="alert">
            {reorderError}
          </p>
        )}
        <NeedsYouLink factoryId={factoryId} />
        {totalTasks(snapshot) === 0 && <p className={styles.notice}>{t("board.empty")}</p>}
        <div className={board.columns}>{columns.map(renderColumn)}</div>
      </div>
      {openTask && <TaskDrawer key={openTask.id} factoryId={factoryId} task={openTask} onClose={closeDrawer} />}
    </div>
  );
}
