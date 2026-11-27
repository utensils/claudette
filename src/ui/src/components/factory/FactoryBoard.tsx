import { useCallback, useEffect, useMemo, useRef, useState, type DragEvent } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { reorderFactoryBacklog } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import type { FactoryTask, RunSummary, StageColumn } from "../../types/factory";
import { BOARD_PANEL_ID } from "./FactoryHeader";
import { NewTaskForm } from "./NewTaskForm";
import { OwnerActions } from "./OwnerActions";
import { TaskCard, type CardReorder } from "./TaskCard";
import { TaskDrawer } from "./TaskDrawer";
import { activeRunsForTask, moveBefore, moveByOne, orderedColumns, sameOrder, totalTasks } from "./factoryModel";
import styles from "./FactoryView.module.css";

const NO_TASKS: FactoryTask[] = [];

/** The board of one factory: owner actions, five read-only stage columns, the drawer. */
export function FactoryBoard({ factoryId }: { factoryId: string }) {
  const { t } = useTranslation("factory");
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const statusError = useAppStore((s) => s.statusErrors[factoryId]);
  const loadError = useAppStore((s) => s.factoryErrors[factoryId]);
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const backends = useAppStore((s) => s.agentBackends);

  const [openTaskId, setOpenTaskId] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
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

  const taskById = useMemo(() => new Map(tasks.map((x) => [x.id, x])), [tasks]);
  const openTask = openTaskId ? (taskById.get(openTaskId) ?? null) : null;
  const now = Date.now();

  const closeDrawer = () => {
    const id = lastOpenedRef.current;
    setOpenTaskId(null);
    if (id) queueMicrotask(() => titleRefs.current.get(id)?.focus());
  };

  const selectRun = (run: RunSummary) => {
    if (!run.workspace_id) return;
    const s = useAppStore.getState();
    s.selectWorkspace(run.workspace_id);
    if (run.chat_session_id) s.selectSession(run.workspace_id, run.chat_session_id);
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

  const renderColumn = (column: StageColumn) => {
    const isBacklog = column.stage === "backlog";
    const byId = new Map(column.tasks.map((x) => [x.id, x]));
    const visible = isBacklog
      ? backlogOrder.flatMap((id) => (byId.has(id) ? [byId.get(id)!] : []))
      : column.tasks;
    const headingId = `factory-col-${column.stage}`;
    return (
      <section key={column.stage} className={styles.column} aria-labelledby={headingId} data-stage={column.stage}>
        <div className={styles.columnHead}>
          <h3 id={headingId} className={styles.columnTitle}>
            {t(`stage.${column.stage}`)}
          </h3>
          <span className={styles.count} aria-label={t("board.count_aria", { count: column.total })}>
            {column.total}
          </span>
          {isBacklog && !adding && snapshot.status !== "archived" && snapshot.status !== "completed" && (
            <button
              type="button"
              className={`${styles.btn} ${styles.columnAction}`}
              onClick={() => setAdding(true)}
            >
              {t("board.new_task")}
            </button>
          )}
        </div>
        {isBacklog && adding && (
          <NewTaskForm factoryId={factoryId} onClose={() => setAdding(false)} />
        )}
        <ul
          className={styles.cards}
          onDragOver={isBacklog && draggingId !== null ? (e) => {
            e.preventDefault();
            setDropBeforeId(null);
          } : undefined}
          onDrop={isBacklog ? dropAtEnd : undefined}
        >
          {visible.map((task, index) => (
            <TaskCard
              key={task.id}
              task={task}
              stage={column.stage}
              runs={activeRunsForTask(snapshot, task.id)}
              updatedAt={taskById.get(task.id)?.updated_at ?? null}
              backends={backends}
              now={now}
              reorder={isBacklog ? reorderFor(task.id, index) : undefined}
              titleRef={(el) => {
                titleRefs.current.set(task.id, el);
              }}
              onOpen={() => {
                lastOpenedRef.current = task.id;
                setOpenTaskId(task.id);
              }}
              onSelectRun={selectRun}
              factoryId={factoryId}
            />
          ))}
        </ul>
        {column.tasks.length < column.total && (
          <p className={styles.columnNote}>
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
        <OwnerActions
          factoryId={factoryId}
          actions={snapshot.open_owner_actions}
          total={snapshot.open_owner_actions_total}
        />
        {totalTasks(snapshot) === 0 && <p className={styles.notice}>{t("board.empty")}</p>}
        <div className={styles.columns}>{columns.map(renderColumn)}</div>
      </div>
      {openTask && <TaskDrawer key={openTask.id} factoryId={factoryId} task={openTask} onClose={closeDrawer} />}
    </div>
  );
}
