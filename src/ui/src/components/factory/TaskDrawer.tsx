import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Icon } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import { updateFactoryTask } from "../../services/tauri";
import { useUnsavedEditor } from "../../hooks/useUnsavedEditor";
import { factoryErrorMessage } from "../../utils/factoryError";
import {
  TASK_RISKS,
  type FactoryRun,
  type FactoryTask,
  type TaskPatch,
  type TaskRisk,
} from "../../types/factory";
import { ApprovalControls } from "./ApprovalControls";
import { parseLines } from "./factoryModel";
import { AcceptanceSection, CostSection, ReviewSection } from "./drawer/Sections";
import { DrawerMeta } from "./drawer/DrawerMeta";
import { RightNow } from "./drawer/RightNow";
import { waitingRound } from "./drawer/roundsModel";
import { StorySection } from "./drawer/StorySection";
import { useTaskDrawerData } from "./drawer/useTaskDrawerData";
import { RunHistory } from "./report/RunHistory";
import { taskHistory } from "./report/reviewRounds";
import { useFactoryEvents } from "./report/useFactoryEvents";
import { taskAgentState } from "./shared/runAgentState";
import drawerStyles from "./drawer/Drawer.module.css";
import styles from "./FactoryView.module.css";

const NO_RUNS: FactoryRun[] = [];
const NO_TASKS: FactoryTask[] = [];

interface TaskDrawerProps {
  factoryId: string;
  task: FactoryTask;
  onClose: () => void;
}

/**
 * Side drawer with everything about one task, most urgent first: where it
 * stands and the buttons (open the PR or its session, edit, stop), what is
 * happening right now (the review loop's question when it waits on you, the
 * active runs, a stall with its actions), the acceptance checklist, the story
 * (decisions, runs, review rounds and your own actions in one timeline, ending
 * with what comes next), the cost by run, and the review rounds with their
 * findings ledger. Below those, collapsed, are the spec and the full run
 * reports and decisions. Backlog tasks can be edited; every other stage is
 * read-only. It reads the stored rows, so a done card whose workspace is
 * archived still opens. The events and the story are read again whenever the
 * factory's snapshot changes, so what is recorded while the drawer is open
 * appears without reopening it.
 */
export function TaskDrawer({ factoryId, task, onClose }: TaskDrawerProps) {
  const { t } = useTranslation("factory");
  const { t: td } = useTranslation("factoryDetail");
  const runs = useAppStore((s) => s.runsByFactory[factoryId]) ?? NO_RUNS;
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const factory = useAppStore((s) => s.factories.find((f) => f.id === factoryId));
  const backends = useAppStore((s) => s.agentBackends);
  const approval = useAppStore((s) =>
    s.statusByFactory[factoryId]?.stages
      .find((c) => c.stage === "awaiting_approval")
      ?.tasks.find((x) => x.id === task.id),
  );
  const approvalActionId = approval?.pending_approval_action_id ?? null;
  // A new object on every refresh of the factory's status, which a
  // `factory-updated` event triggers: the cue to read what the log gained.
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const deliveryMode = snapshot?.delivery_mode ?? factory?.delivery_mode ?? "per_task_pr";
  const { events, error: eventsError } = useFactoryEvents(factoryId, task.id, snapshot);
  const { story, storyError, rounds, roundsError, refresh } = useTaskDrawerData(factoryId, task.id, snapshot);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    closeRef.current?.focus();
  }, [task.id]);

  const history = useMemo(() => taskHistory(runs, events ?? [], task.id), [runs, events, task.id]);
  const decisions = useMemo(
    () => (events ?? []).filter((e) => e.kind === "decision" && e.task_id === task.id),
    [events, task.id],
  );
  const titles = useMemo(() => new Map(tasks.map((x) => [x.id, x.title])), [tasks]);
  const activeRuns = useMemo(
    () =>
      (snapshot?.active_runs ?? []).filter(
        (r) => r.task_id === task.id && (r.status === "running" || r.status === "queued" || r.status === "needs_attention"),
      ),
    [snapshot, task.id],
  );
  const summary = useMemo(
    () => snapshot?.stages.flatMap((c) => c.tasks).find((x) => x.id === task.id),
    [snapshot, task.id],
  );
  const titleOf = useMemo(() => (id: string) => titles.get(id) ?? null, [titles]);
  const now = Date.now();
  const waiting = waitingRound(rounds);
  const agentState = waiting
    ? "needs-you"
    : taskAgentState(
        { blocked: !!task.blocked_reason, pending_approval_action_id: approvalActionId },
        task.stage,
        activeRuns,
      );
  const reviewRound = summary?.review_round ?? (rounds.length > 0 ? rounds[rounds.length - 1].round : null);

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Escape") {
      // The loop editor is a modal over the drawer: Escape closes that first.
      if (document.querySelector('[role="dialog"][aria-modal="true"]')) return;
      e.stopPropagation();
      onClose();
    }
  };

  return (
    <aside
      className={styles.drawer}
      role="dialog"
      aria-modal="false"
      aria-label={t("drawer.aria", { title: task.title })}
      onKeyDown={onKeyDown}
    >
      <div className={styles.drawerHead}>
        <AgentStatus state={agentState} size="2x" />
        <h3 className={styles.drawerTitle}>{task.title}</h3>
        <button
          type="button"
          ref={closeRef}
          className={styles.iconBtn}
          onClick={onClose}
          aria-label={t("drawer.close")}
        >
          <Icon name="close" size={14} />
        </button>
      </div>
      <div className={styles.drawerBody}>
        <DrawerMeta
          factoryId={factoryId}
          task={task}
          story={story}
          activeRuns={activeRuns}
          reviewRound={reviewRound}
          now={now}
          onEdit={task.stage === "backlog" && !editing ? () => setEditing(true) : null}
          onChanged={refresh}
        />

        {(approvalActionId != null || !!approval?.changes_requested) && (
          <ApprovalControls
            factoryId={factoryId}
            taskId={task.id}
            taskTitle={task.title}
            actionId={approvalActionId}
            changesRequested={approval?.changes_requested}
            requestedBySomeoneElse={approval?.changes_requested_by_someone_else}
            deliveryMode={deliveryMode}
          />
        )}

        {editing && task.stage === "backlog" && (
          <TaskEditForm task={task} onDone={() => setEditing(false)} factoryId={factoryId} />
        )}

        <RightNow
          factoryId={factoryId}
          taskId={task.id}
          taskTitle={task.title}
          workspaceId={task.workspace_id}
          story={story}
          rounds={rounds}
          runs={runs}
          activeRuns={activeRuns}
          stall={summary?.stall ?? null}
          backends={backends}
          titleOf={titleOf}
          now={now}
          onChanged={refresh}
        />
        <AcceptanceSection task={task} items={story?.acceptance_items ?? null} />
        <StorySection story={story} error={storyError} runs={runs} backends={backends} deliveryMode={deliveryMode} />
        <CostSection lines={story?.cost_by_run ?? []} />
        <ReviewSection
          factoryId={factoryId}
          task={task}
          events={events ?? []}
          runs={runs}
          rounds={rounds}
          roundsError={roundsError}
          onChanged={refresh}
        />

        {!(editing && task.stage === "backlog") && (
          <details className={drawerStyles.disclosure} data-section="spec">
            <summary>{td("spec_group.title")}</summary>
            <div className={drawerStyles.disclosureBody}>
              <section className={styles.section}>
                <h4>{t("drawer.spec")}</h4>
                {task.spec.trim() ? (
                  <p className={styles.prose}>{task.spec}</p>
                ) : (
                  <p className={styles.muted}>{t("drawer.none")}</p>
                )}
              </section>
              <section className={styles.section}>
                <h4>{t("drawer.out_of_scope")}</h4>
                {task.out_of_scope.trim() ? (
                  <p className={styles.prose}>{task.out_of_scope}</p>
                ) : (
                  <p className={styles.muted}>{t("drawer.none")}</p>
                )}
              </section>
              <section className={styles.section}>
                <h4>{t("drawer.depends_on")}</h4>
                {task.depends_on.length > 0 ? (
                  <ul>
                    {task.depends_on.map((id) => (
                      <li key={id}>{titles.get(id) ?? id}</li>
                    ))}
                  </ul>
                ) : (
                  <p className={styles.muted}>{t("drawer.none")}</p>
                )}
              </section>
              <section className={styles.section}>
                <h4>{t("drawer.hot_files")}</h4>
                {task.hot_files.length > 0 ? (
                  <ul>
                    {task.hot_files.map((f) => (
                      <li key={f}>
                        <code>{f}</code>
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className={styles.muted}>{t("drawer.none")}</p>
                )}
              </section>
            </div>
          </details>
        )}

        <details className={drawerStyles.disclosure} data-section="records">
          <summary>{td("records.title")}</summary>
          <div className={drawerStyles.disclosureBody}>
            <section className={styles.section} aria-label={t("drawer.history")}>
              <h4>{t("drawer.history")}</h4>
              {history.length === 0 ? (
                <p className={styles.muted}>{t("drawer.no_runs")}</p>
              ) : (
                <RunHistory entries={history} backends={backends} now={now} />
              )}
            </section>

            <section className={styles.section} aria-label={t("drawer.decisions")}>
              <h4>{t("drawer.decisions")}</h4>
              {eventsError && (
                <p className={styles.inlineError} role="alert">
                  {eventsError}
                </p>
              )}
              {events === null ? (
                eventsError ? null : (
                  <p className={styles.muted}>{t("loading")}</p>
                )
              ) : decisions.length === 0 ? (
                <p className={styles.muted}>{t("drawer.no_decisions")}</p>
              ) : (
                <ul>
                  {decisions.map((d) => (
                    <li key={d.id}>
                      {d.seq != null ? `D${d.seq} ` : ""}
                      {d.body}
                    </li>
                  ))}
                </ul>
              )}
            </section>
          </div>
        </details>
      </div>
    </aside>
  );
}

function TaskEditForm({
  task,
  factoryId,
  onDone,
}: {
  task: FactoryTask;
  factoryId: string;
  onDone: () => void;
}) {
  const { t } = useTranslation("factory");
  const [title, setTitle] = useState(task.title);
  const [spec, setSpec] = useState(task.spec);
  const [acceptance, setAcceptance] = useState(task.acceptance.join("\n"));
  const [outOfScope, setOutOfScope] = useState(task.out_of_scope);
  const [hotFiles, setHotFiles] = useState(task.hot_files.join("\n"));
  const [risk, setRisk] = useState<TaskRisk>(task.risk);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // What saving would change.
  const patch: TaskPatch = {};
  if (title.trim() !== task.title) patch.title = title.trim();
  if (spec !== task.spec) patch.spec = spec;
  const nextAcceptance = parseLines(acceptance);
  if (nextAcceptance.join("\n") !== task.acceptance.join("\n")) patch.acceptance = nextAcceptance;
  if (outOfScope !== task.out_of_scope) patch.out_of_scope = outOfScope;
  const nextHot = parseLines(hotFiles);
  if (nextHot.join("\n") !== task.hot_files.join("\n")) patch.hot_files = nextHot;
  if (risk !== task.risk) patch.risk = risk;
  useUnsavedEditor(Object.keys(patch).length > 0);

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim() || busy) return;
    if (Object.keys(patch).length === 0) {
      onDone();
      return;
    }
    setBusy(true);
    setError(null);
    try {
      await updateFactoryTask(task.id, patch);
      await useAppStore.getState().handleFactoryUpdated({ factory_id: factoryId });
      onDone();
    } catch (err) {
      setError(factoryErrorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <form className={styles.form} onSubmit={(e) => void submit(e)} aria-label={t("drawer.edit_aria")}>
      <label className={styles.fieldLabel}>
        {t("new_task.title")}
        <input className={styles.input} value={title} onChange={(e) => setTitle(e.target.value)} required />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.spec")}
        <textarea className={styles.input} rows={4} value={spec} onChange={(e) => setSpec(e.target.value)} />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.acceptance")}
        <textarea
          className={styles.input}
          rows={4}
          value={acceptance}
          onChange={(e) => setAcceptance(e.target.value)}
          placeholder={t("new_task.acceptance_hint")}
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("drawer.out_of_scope")}
        <textarea
          className={styles.input}
          rows={2}
          value={outOfScope}
          onChange={(e) => setOutOfScope(e.target.value)}
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("drawer.hot_files")}
        <textarea
          className={styles.input}
          rows={2}
          value={hotFiles}
          onChange={(e) => setHotFiles(e.target.value)}
          placeholder={t("drawer.hot_files_hint")}
        />
      </label>
      <label className={styles.fieldLabel}>
        {t("new_task.risk")}
        <select className={styles.input} value={risk} onChange={(e) => setRisk(e.target.value as TaskRisk)}>
          {TASK_RISKS.map((r) => (
            <option key={r} value={r}>
              {t(`risk.${r}`)}
            </option>
          ))}
        </select>
      </label>
      {error && (
        <p className={styles.inlineError} role="alert">
          {error}
        </p>
      )}
      <div className={styles.formActions}>
        <button type="button" className={styles.btn} onClick={onDone}>
          {t("common.cancel")}
        </button>
        <button type="submit" className={`${styles.btn} ${styles.btnPrimary}`} disabled={busy || !title.trim()}>
          {t("drawer.save")}
        </button>
      </div>
    </form>
  );
}
