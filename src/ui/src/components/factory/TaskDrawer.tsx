import { useEffect, useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { X } from "lucide-react";
import { useAppStore } from "../../stores/useAppStore";
import { listFactoryEvents, openUrl, updateFactoryTask } from "../../services/tauri";
import { factoryErrorMessage } from "../../utils/factoryError";
import {
  TASK_RISKS,
  type FactoryEvent,
  type FactoryRun,
  type FactoryTask,
  type ReviewVerdict,
  type TaskPatch,
  type TaskRisk,
} from "../../types/factory";
import { ApprovalControls } from "./ApprovalControls";
import { agentLabel, formatAge, parseLines, reportSummary } from "./factoryModel";
import styles from "./FactoryView.module.css";

const NO_RUNS: FactoryRun[] = [];
const NO_TASKS: FactoryTask[] = [];

function reportOutcome(report: unknown): { verdict?: ReviewVerdict; status?: string } {
  if (!report || typeof report !== "object") return {};
  const r = report as { verdict?: unknown; status?: unknown };
  return {
    verdict: r.verdict === "approve" || r.verdict === "changes_requested" ? r.verdict : undefined,
    status: typeof r.status === "string" ? r.status : undefined,
  };
}

interface TaskDrawerProps {
  factoryId: string;
  task: FactoryTask;
  onClose: () => void;
}

/**
 * Side drawer with everything about one task: its definition, run history
 * with each settled run's report summary, and the decisions that touch it.
 * Backlog tasks can be edited; every other stage is read-only. It reads the
 * stored rows, so a done card whose workspace is archived still opens.
 */
export function TaskDrawer({ factoryId, task, onClose }: TaskDrawerProps) {
  const { t, i18n } = useTranslation("factory");
  const runs = useAppStore((s) => s.runsByFactory[factoryId]) ?? NO_RUNS;
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const backends = useAppStore((s) => s.agentBackends);
  const approval = useAppStore((s) =>
    s.statusByFactory[factoryId]?.stages
      .find((c) => c.stage === "awaiting_approval")
      ?.tasks.find((x) => x.id === task.id),
  );
  const approvalActionId = approval?.pending_approval_action_id ?? null;
  const closeRef = useRef<HTMLButtonElement>(null);
  const [editing, setEditing] = useState(false);
  const [events, setEvents] = useState<FactoryEvent[] | null>(null);
  const [eventsError, setEventsError] = useState<string | null>(null);

  useEffect(() => {
    closeRef.current?.focus();
  }, [task.id]);

  useEffect(() => {
    let cancelled = false;
    setEvents(null);
    setEventsError(null);
    listFactoryEvents(factoryId)
      .then((list) => {
        if (!cancelled) setEvents(list);
      })
      .catch((err) => {
        if (!cancelled) setEventsError(factoryErrorMessage(err));
      });
    return () => {
      cancelled = true;
    };
  }, [factoryId, task.id]);

  const history = useMemo(
    () =>
      runs
        .filter((r) => r.task_id === task.id)
        .sort((a, b) => a.created_at.localeCompare(b.created_at)),
    [runs, task.id],
  );
  const decisions = useMemo(
    () => (events ?? []).filter((e) => e.kind === "decision" && e.task_id === task.id),
    [events, task.id],
  );
  const titles = useMemo(() => new Map(tasks.map((x) => [x.id, x.title])), [tasks]);
  const now = Date.now();

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "Escape") {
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
        <h3 className={styles.drawerTitle}>{task.title}</h3>
        <button
          type="button"
          ref={closeRef}
          className={styles.iconBtn}
          onClick={onClose}
          aria-label={t("drawer.close")}
        >
          <X size={14} />
        </button>
      </div>
      <div className={styles.drawerBody}>
        <div className={styles.markers}>
          <span className={styles.marker}>{t(`stage.${task.stage}`)}</span>
          <span className={`${styles.marker} ${task.risk === "risky" ? styles.marker_risky : ""}`}>
            {t(`risk.${task.risk}`)}
          </span>
          {task.blocked_reason && (
            <span className={`${styles.marker} ${styles.marker_blocked}`}>
              {t("card.blocked")}: {task.blocked_reason}
            </span>
          )}
          {task.pr_url && task.pr_number != null && (
            <button
              type="button"
              className={styles.linkBtn}
              onClick={() => void openUrl(task.pr_url as string).catch(() => {})}
            >
              {t("card.pr", { number: task.pr_number })}
            </button>
          )}
        </div>

        {(approvalActionId != null || !!approval?.changes_requested) && (
          <ApprovalControls
            factoryId={factoryId}
            taskId={task.id}
            taskTitle={task.title}
            actionId={approvalActionId}
            changesRequested={approval?.changes_requested}
          />
        )}

        {editing && task.stage === "backlog" ? (
          <TaskEditForm
            task={task}
            onDone={() => setEditing(false)}
            factoryId={factoryId}
          />
        ) : (
          <>
            {task.stage === "backlog" && (
              <div>
                <button type="button" className={styles.btn} onClick={() => setEditing(true)}>
                  {t("drawer.edit")}
                </button>
              </div>
            )}
            <section className={styles.section}>
              <h4>{t("drawer.spec")}</h4>
              {task.spec.trim() ? (
                <p className={styles.prose}>{task.spec}</p>
              ) : (
                <p className={styles.muted}>{t("drawer.none")}</p>
              )}
            </section>
            <section className={styles.section}>
              <h4>{t("drawer.acceptance")}</h4>
              {task.acceptance.length > 0 ? (
                <ul>
                  {task.acceptance.map((a, i) => (
                    <li key={i}>{a}</li>
                  ))}
                </ul>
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
          </>
        )}

        <section className={styles.section} aria-label={t("drawer.history")}>
          <h4>{t("drawer.history")}</h4>
          {history.length === 0 ? (
            <p className={styles.muted}>{t("drawer.no_runs")}</p>
          ) : (
            <ol className={styles.history}>
              {history.map((run) => {
                const summary = reportSummary(run.report);
                const outcome = reportOutcome(run.report);
                const when = formatAge(run.finished_at ?? run.started_at ?? run.created_at, now, i18n.language);
                return (
                  <li key={run.id} className={styles.historyItem}>
                    <div className={styles.historyHead}>
                      <strong>{t(`role_kind.${run.role_kind}`)}</strong>
                      <span>{agentLabel(run.backend_id, run.model, backends, t("card.default_agent"))}</span>
                      <span className={styles.historyOutcome}>{t(`run_status.${run.status}`)}</span>
                      {outcome.verdict && (
                        <span className={styles.historyOutcome}>{t(`verdict.${outcome.verdict}`)}</span>
                      )}
                      {outcome.status && !outcome.verdict && (
                        <span className={styles.historyOutcome}>
                          {t(`report_status.${outcome.status}`, { defaultValue: outcome.status })}
                        </span>
                      )}
                      {when && <span className={styles.muted}>{when}</span>}
                    </div>
                    {run.error && <p className={styles.inlineError}>{run.error}</p>}
                    {summary && <p className={styles.historySummary}>{summary}</p>}
                  </li>
                );
              })}
            </ol>
          )}
        </section>

        <section className={styles.section} aria-label={t("drawer.decisions")}>
          <h4>{t("drawer.decisions")}</h4>
          {eventsError ? (
            <p className={styles.inlineError} role="alert">
              {eventsError}
            </p>
          ) : events === null ? (
            <p className={styles.muted}>{t("loading")}</p>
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

  const submit = async (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim() || busy) return;
    const patch: TaskPatch = {};
    if (title.trim() !== task.title) patch.title = title.trim();
    if (spec !== task.spec) patch.spec = spec;
    const nextAcceptance = parseLines(acceptance);
    if (nextAcceptance.join("\n") !== task.acceptance.join("\n")) patch.acceptance = nextAcceptance;
    if (outOfScope !== task.out_of_scope) patch.out_of_scope = outOfScope;
    const nextHot = parseLines(hotFiles);
    if (nextHot.join("\n") !== task.hot_files.join("\n")) patch.hot_files = nextHot;
    if (risk !== task.risk) patch.risk = risk;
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
