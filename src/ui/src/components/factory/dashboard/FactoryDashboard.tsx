import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryRun, FactoryTask } from "../../../types/factory";
import { DASHBOARD_PANEL_ID } from "../FactoryHeader";
import { agentLabel, doneTasks, totalTasks } from "../factoryModel";
import { Bars, STACK_ORDER, SpendChart, StageChart } from "./DashboardCharts";
import {
  agentStats,
  cachedShare,
  cumulativeSpend,
  cycleTimes,
  firstPassByTask,
  firstPassRate,
  fixRoundsByTask,
  meanFixRounds,
  median,
  spendByModel,
  spendByRole,
  splitModelKey,
  stageCountsOverTime,
  topTasks,
} from "./dashboardModel";
import { useFormatters } from "./useFormatters";
import styles from "./Dashboard.module.css";

const NO_TASKS: FactoryTask[] = [];
const NO_RUNS: FactoryRun[] = [];
/** Refresh cadence while the tab is shown; `factory-updated` refreshes sooner. */
const POLL_MS = 30_000;
/** Task rows in the progress table before "Show all". */
const TASK_ROWS = 20;
const HARNESS_KEYS = {
  claude_code: "dashboard.harness_claude_code",
  codex_app_server: "dashboard.harness_codex",
  antigravity_acp: "dashboard.harness_antigravity",
} as const;

function harnessKey(harness: string) {
  return Object.hasOwn(HARNESS_KEYS, harness) ? HARNESS_KEYS[harness as keyof typeof HARNESS_KEYS] : null;
}

interface FactoryDashboardProps {
  factoryId: string;
  /** False while another tab covers it: it stays mounted but stops polling. */
  visible: boolean;
}

/**
 * The per-factory dashboard: progress (stages over time, done of total,
 * cycle time, fix rounds, first-pass review rate), agents by role, backend
 * and model, spend (total with its estimated part, by role, by model and
 * harness, top tasks, over time against the budget) and tokens.
 */
export function FactoryDashboard({ factoryId, visible }: FactoryDashboardProps) {
  const { t } = useTranslation("factory");
  const fmt = useFormatters();
  const factory = useAppStore((s) => s.factories.find((f) => f.id === factoryId));
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const runs = useAppStore((s) => s.runsByFactory[factoryId]) ?? NO_RUNS;
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const usage = useAppStore((s) => s.usageByFactory[factoryId]);
  const insights = useAppStore((s) => s.insightsByFactory[factoryId]);
  const insightsError = useAppStore((s) => s.insightsErrors[factoryId]);
  const statusError = useAppStore((s) => s.statusErrors[factoryId]);
  const usageError = useAppStore((s) => s.usageErrors[factoryId]);
  const backends = useAppStore((s) => s.agentBackends);
  const [now, setNow] = useState(() => Date.now());
  const [allTasks, setAllTasks] = useState(false);

  useEffect(() => {
    if (!visible) return;
    const refresh = () => {
      setNow(Date.now());
      const s = useAppStore.getState();
      if (!(factoryId in s.tasksByFactory)) void s.loadFactory(factoryId);
      void s.loadFactoryStatus(factoryId);
      void s.loadFactoryUsage(factoryId);
      void s.loadFactoryInsights(factoryId);
    };
    refresh();
    const timer = setInterval(refresh, POLL_MS);
    return () => clearInterval(timer);
  }, [factoryId, visible]);

  const timeline = insights?.timeline;
  const stagePoints = useMemo(() => stageCountsOverTime(tasks, timeline ?? [], now), [tasks, timeline, now]);
  const cycles = useMemo(() => cycleTimes(timeline ?? []), [timeline]);
  const fixes = useMemo(() => fixRoundsByTask(runs), [runs]);
  const passes = useMemo(() => firstPassByTask(runs), [runs]);
  const agents = useMemo(() => agentStats(runs.filter((r) => r.role_kind !== "lead")), [runs]);
  const spendPoints = useMemo(() => cumulativeSpend(insights?.spend_by_hour ?? [], now), [insights, now]);
  const costByTask = useMemo(() => new Map((usage?.by_task ?? []).map((x) => [x.task_id, x])), [usage]);

  const panel = (body: ReactNode) => (
    <div className={styles.pane} id={DASHBOARD_PANEL_ID} role="tabpanel" aria-labelledby="factory-tab-dashboard">
      <div className={styles.scroll}>{body}</div>
    </div>
  );

  const error = insightsError ?? statusError ?? usageError;
  const errorBox = error && (
    <div className={styles.error} role="alert">
      <span>{t("dashboard.load_error", { message: error })}</span>
      <button
        type="button"
        className={styles.btn}
        onClick={() => {
          const s = useAppStore.getState();
          void s.loadFactoryStatus(factoryId);
          void s.loadFactoryUsage(factoryId);
          void s.loadFactoryInsights(factoryId);
        }}
      >
        {t("board.retry")}
      </button>
    </div>
  );

  if (!snapshot || !usage || !insights) {
    return panel(
      <>
        {errorBox}
        {!error && (
          <p className={styles.notice} role="status">
            {t("loading")}
          </p>
        )}
      </>,
    );
  }

  const nothingRan = runs.every((r) => r.role_kind === "lead") && usage.spent_usd === 0 && usage.input_tokens + usage.output_tokens === 0;
  const medianCycle = median([...cycles.values()]);
  const fixMean = meanFixRounds(runs);
  const passRate = firstPassRate(runs);
  const cached = cachedShare(usage);
  const priced = usage.spent_usd > 0;
  const budget = factory?.budget_usd ?? snapshot.spend.budget_usd;
  const current = stagePoints[stagePoints.length - 1]?.counts;

  const roleRows = spendByRole(usage).map((g) => ({
    key: g.key,
    label: t(`role_kind.${g.key}`, { defaultValue: g.key }),
    value: g.cost,
    text: g.turns > 0 && g.cost === 0 ? t("header.spend_none") : fmt.usd(g.cost, g.estimated > 0),
  }));
  const modelRows = spendByModel(usage).map((g) => {
    const { harness, model } = splitModelKey(g.key);
    const key = harness ? harnessKey(harness) : null;
    const harnessText = key ? t(key) : harness;
    return {
      key: g.key,
      label: [harnessText, model ?? t("dashboard.unknown_model")].filter(Boolean).join(" · "),
      value: g.cost,
      text: g.cost === 0 ? t("header.spend_none") : fmt.usd(g.cost, g.estimated > 0),
    };
  });
  const taskRows = topTasks(usage, tasks).map((x) => ({
    key: x.task_id,
    label: x.title,
    value: x.cost,
    text: x.cost === 0 ? t("header.spend_none") : fmt.usd(x.cost, (x.estimated_cost ?? 0) > 0),
  }));

  const progressTasks = [...tasks].sort(
    (a, b) =>
      STACK_ORDER.indexOf(a.stage) - STACK_ORDER.indexOf(b.stage) || a.sort_order - b.sort_order,
  );
  const shownTasks = allTasks ? progressTasks : progressTasks.slice(0, TASK_ROWS);

  return panel(
    <>
      {errorBox}
      <ul className={styles.tiles} aria-label={t("dashboard.tiles_aria")}>
        <li className={styles.tile}>
          <span className={styles.tileValue}>
            {snapshot.spend.active_workers} / {snapshot.spend.max_workers}
          </span>
          <span className={styles.tileLabel}>
            {t("dashboard.tile_workers", { count: snapshot.spend.active_workers })}
          </span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>
            {doneTasks(snapshot)} / {totalTasks(snapshot)}
          </span>
          <span className={styles.tileLabel}>{t("dashboard.tile_done")}</span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>{priced ? fmt.usd(usage.spent_usd) : t("header.spend_none")}</span>
          <span className={styles.tileLabel}>
            {usage.estimated_usd > 0
              ? t("dashboard.tile_spent_estimated", { amount: fmt.usd(usage.estimated_usd) })
              : t("dashboard.tile_spent")}
          </span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>{fmt.tokens(usage.input_tokens + usage.output_tokens)}</span>
          <span className={styles.tileLabel}>
            {cached !== null
              ? t("dashboard.tile_tokens_cached", { share: fmt.percent(cached) })
              : t("dashboard.tile_tokens")}
          </span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>{fixMean === null ? "—" : fixMean.toFixed(1)}</span>
          <span className={styles.tileLabel}>{t("dashboard.tile_fix_rounds")}</span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>{medianCycle === null ? "—" : fmt.duration(medianCycle)}</span>
          <span className={styles.tileLabel}>{t("dashboard.tile_cycle")}</span>
        </li>
        <li className={styles.tile}>
          <span className={styles.tileValue}>{passRate === null ? "—" : fmt.percent(passRate)}</span>
          <span className={styles.tileLabel}>{t("dashboard.tile_first_pass")}</span>
        </li>
      </ul>

      {nothingRan && <p className={styles.notice}>{t("dashboard.empty")}</p>}

      <section className={styles.section} aria-labelledby="factory-dash-progress">
        <h3 id="factory-dash-progress" className={styles.sectionTitle}>
          {t("dashboard.progress")}
        </h3>
        {stagePoints.length > 1 && current && (
          <figure className={styles.figure}>
            <StageChart
              points={stagePoints}
              label={t("dashboard.stages_chart_aria", {
                summary: STACK_ORDER.map((s) => `${t(`stage.${s}`)} ${current[s]}`).join(", "),
              })}
            />
            <figcaption>
              <ul className={styles.legend}>
                {STACK_ORDER.map((s) => (
                  <li key={s}>
                    <i className={`${styles.swatch} ${styles[`stage_${s}`]}`} aria-hidden="true" />
                    {t(`stage.${s}`)} {current[s]}
                  </li>
                ))}
              </ul>
            </figcaption>
          </figure>
        )}
        {progressTasks.length > 0 && (
          <div className={styles.tableWrap}>
            <table className={styles.table}>
              <thead>
                <tr>
                  <th scope="col">{t("dashboard.col_task")}</th>
                  <th scope="col">{t("dashboard.col_stage")}</th>
                  <th scope="col">{t("dashboard.col_cycle")}</th>
                  <th scope="col">{t("dashboard.col_fix_rounds")}</th>
                  <th scope="col">{t("dashboard.col_first_pass")}</th>
                  <th scope="col">{t("dashboard.col_cost")}</th>
                </tr>
              </thead>
              <tbody>
                {shownTasks.map((task) => {
                  const cycle = cycles.get(task.id);
                  const pass = passes.get(task.id);
                  const cost = costByTask.get(task.id);
                  return (
                    <tr key={task.id} data-task-id={task.id}>
                      <th scope="row" className={styles.taskCell} title={task.title}>
                        {task.title}
                      </th>
                      <td>{t(`stage.${task.stage}`)}</td>
                      <td>{cycle === undefined ? "—" : fmt.duration(cycle)}</td>
                      <td>{fixes.get(task.id) ?? 0}</td>
                      <td>{pass ? t(`dashboard.first_pass_${pass}`) : "—"}</td>
                      <td>{cost && cost.cost > 0 ? fmt.usd(cost.cost, (cost.estimated_cost ?? 0) > 0) : "—"}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
            {progressTasks.length > TASK_ROWS && (
              <button type="button" className={styles.btn} onClick={() => setAllTasks((v) => !v)}>
                {allTasks
                  ? t("dashboard.show_fewer")
                  : t("dashboard.show_all", { count: progressTasks.length })}
              </button>
            )}
          </div>
        )}
      </section>

      <section className={styles.section} aria-labelledby="factory-dash-agents">
        <h3 id="factory-dash-agents" className={styles.sectionTitle}>
          {t("dashboard.agents")}
        </h3>
        {agents.length === 0 ? (
          <p className={styles.muted}>{t("dashboard.no_runs")}</p>
        ) : (
          <div className={styles.tableWrap}>
            <table className={styles.table}>
              <thead>
                <tr>
                  <th scope="col">{t("dashboard.col_role")}</th>
                  <th scope="col">{t("dashboard.col_agent")}</th>
                  <th scope="col">{t("dashboard.col_runs")}</th>
                  <th scope="col">{t("run_status.completed")}</th>
                  <th scope="col">{t("run_status.failed")}</th>
                  <th scope="col">{t("run_status.timed_out")}</th>
                  <th scope="col">{t("run_status.stopped")}</th>
                  <th scope="col">{t("dashboard.col_active")}</th>
                  <th scope="col">{t("dashboard.col_median")}</th>
                </tr>
              </thead>
              <tbody>
                {agents.map((a) => (
                  <tr key={`${a.roleKind}|${a.backendId}|${a.model}`}>
                    <th scope="row">{t(`role_kind.${a.roleKind}`)}</th>
                    <td>{agentLabel(a.backendId, a.model, backends, t("card.default_agent"))}</td>
                    <td>{a.runs}</td>
                    <td>{a.completed}</td>
                    <td>{a.failed}</td>
                    <td>{a.timedOut}</td>
                    <td>{a.stopped}</td>
                    <td>{a.active}</td>
                    <td>{a.medianMs === null ? "—" : fmt.duration(a.medianMs)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}
      </section>

      <section className={styles.section} aria-labelledby="factory-dash-spend">
        <h3 id="factory-dash-spend" className={styles.sectionTitle}>
          {t("dashboard.spend")}
        </h3>
        <p className={styles.muted}>
          {!priced
            ? t("dashboard.spend_unpriced")
            : usage.estimated_usd > 0
              ? t("dashboard.spend_total_estimated", {
                  amount: fmt.usd(usage.spent_usd),
                  estimated: fmt.usd(usage.estimated_usd),
                })
              : t("dashboard.spend_total", { amount: fmt.usd(usage.spent_usd) })}
          {budget != null && ` ${t("dashboard.budget", { amount: fmt.usd(budget) })}`}
        </p>
        {spendPoints.length > 1 && (
          <figure className={styles.figure}>
            <SpendChart
              points={spendPoints}
              budget={budget ?? null}
              label={t("dashboard.spend_chart_aria", { amount: fmt.usd(usage.spent_usd) })}
            />
            <figcaption>
              <ul className={styles.legend}>
                <li>
                  <i className={`${styles.swatch} ${styles.swatchSpend}`} aria-hidden="true" />
                  {t("dashboard.legend_spend")}
                </li>
                <li>
                  <i className={`${styles.swatch} ${styles.swatchEstimated}`} aria-hidden="true" />
                  {t("dashboard.legend_estimated")}
                </li>
                {budget != null && (
                  <li>
                    <i className={`${styles.swatch} ${styles.swatchBudget}`} aria-hidden="true" />
                    {t("dashboard.budget", { amount: fmt.usd(budget) })}
                  </li>
                )}
                <li className={styles.muted}>
                  {fmt.day(spendPoints[0].at)} – {fmt.day(spendPoints[spendPoints.length - 1].at)}
                </li>
              </ul>
            </figcaption>
          </figure>
        )}
        <div className={styles.columns}>
          {roleRows.length > 0 && (
            <div>
              <h4 className={styles.subTitle}>{t("dashboard.by_role")}</h4>
              <Bars rows={roleRows} label={t("dashboard.by_role")} />
            </div>
          )}
          {modelRows.length > 0 && (
            <div>
              <h4 className={styles.subTitle}>{t("dashboard.by_model")}</h4>
              <Bars rows={modelRows} label={t("dashboard.by_model")} />
            </div>
          )}
          {taskRows.length > 0 && (
            <div>
              <h4 className={styles.subTitle}>{t("dashboard.top_tasks")}</h4>
              <Bars rows={taskRows} label={t("dashboard.top_tasks")} />
            </div>
          )}
        </div>
      </section>

      <section className={styles.section} aria-labelledby="factory-dash-tokens">
        <h3 id="factory-dash-tokens" className={styles.sectionTitle}>
          {t("dashboard.tokens")}
        </h3>
        <dl className={styles.tokens}>
          <div>
            <dt>{t("dashboard.tokens_input")}</dt>
            <dd>{fmt.tokens(usage.input_tokens)}</dd>
          </div>
          <div>
            <dt>{t("dashboard.tokens_output")}</dt>
            <dd>{fmt.tokens(usage.output_tokens)}</dd>
          </div>
          <div>
            <dt>{t("dashboard.tokens_cache")}</dt>
            <dd>{fmt.tokens(usage.cache_read_tokens)}</dd>
          </div>
        </dl>
      </section>
    </>,
  );
}
