import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { restoreSessionIfArchived } from "../restoreSessionIfArchived";
import type { FactoryRun, FactoryTask, UsageTotals } from "../../../types/factory";
import { SegmentedControl } from "../../ui";
import { useOverviewLoad } from "../board/useBoardOverview";
import { TRACKS_PANEL_ID } from "../FactoryHeader";
import { agentLabel } from "../factoryModel";
import { useFormatters } from "../dashboard/useFormatters";
import {
  TRACK_ROW_PAGE,
  ZOOM_PRESETS,
  axisTicks,
  buildTrackRows,
  buildWorkerTracks,
  inWindow,
  percentAt,
  splitIdleRows,
  timeWindow,
  windowFor,
  type TrackRow,
  type TrackSegment,
  type Zoom,
} from "./tracksModel";
import { WorkerRows } from "./WorkerRows";
import styles from "./Tracks.module.css";

/** The by-worker layout leaves this share of the window after "now" for the up-next sketches. */
const WORKER_PAD = 0.15;

type Layout = "worker" | "task";

const NO_TASKS: FactoryTask[] = [];
const NO_RUNS: FactoryRun[] = [];
/** Height of one lane in a row, in pixels. */
const LANE_PX = 20;
/** How often the "now" line and live segments move while the tab is shown. */
const TICK_MS = 30_000;

interface FactoryTracksProps {
  factoryId: string;
  /** False while another tab covers it: it stays mounted but stops ticking. */
  visible: boolean;
}

/**
 * The Tracks tab: one row per task on a shared time axis, a segment per
 * run coloured and labelled by role, markers for stage changes and review
 * verdicts, and spans for attention and "waiting on you". At most
 * {@link TRACK_ROW_PAGE} rows render until the owner asks for more.
 */
export function FactoryTracks({ factoryId, visible }: FactoryTracksProps) {
  const { t } = useTranslation("factory");
  const fmt = useFormatters();
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const runs = useAppStore((s) => s.runsByFactory[factoryId]) ?? NO_RUNS;
  const insights = useAppStore((s) => s.insightsByFactory[factoryId]);
  const insightsError = useAppStore((s) => s.insightsErrors[factoryId]);
  const backends = useAppStore((s) => s.agentBackends);
  const workspaces = useAppStore((s) => s.workspaces);
  const snapshot = useAppStore((s) => s.statusByFactory[factoryId]);
  const maxWorkersSetting = useAppStore((s) => s.factories.find((f) => f.id === factoryId)?.max_workers);

  // UI-only: not persisted, not shared with other factories' tabs.
  const [layout, setLayout] = useState<Layout>("worker");
  const [zoom, setZoom] = useState<Zoom>("6h");
  const [limit, setLimit] = useState(TRACK_ROW_PAGE);
  const [now, setNow] = useState(() => Date.now());
  const [hover, setHover] = useState<string | null>(null);

  useEffect(() => {
    if (!visible) return;
    setNow(Date.now());
    const s = useAppStore.getState();
    if (!(factoryId in s.tasksByFactory)) void s.loadFactory(factoryId);
    if (!(factoryId in s.statusByFactory)) void s.loadFactoryStatus(factoryId);
    void s.loadFactoryInsights(factoryId);
    const timer = setInterval(() => setNow(Date.now()), TICK_MS);
    return () => clearInterval(timer);
  }, [factoryId, visible]);

  const runUsage = useMemo(
    () => new Map<string, UsageTotals>((insights?.by_run ?? []).map((r) => [r.run_id, r])),
    [insights],
  );
  const rows = useMemo(
    () => buildTrackRows({ tasks, runs, timeline: insights?.timeline ?? [], runUsage, now }),
    [tasks, runs, insights, runUsage, now],
  );
  // The same overview load the board makes: lanes, needs and the ready queue.
  const { overview, unavailable } = useOverviewLoad(factoryId, snapshot);
  const worker = useMemo(
    () =>
      buildWorkerTracks({
        tasks,
        runs,
        timeline: insights?.timeline ?? [],
        lanes: overview?.lanes ?? [],
        needsYou: overview?.needs_you ?? [],
        upNext: overview?.up_next ?? [],
        maxWorkers: overview?.max_workers ?? maxWorkersSetting ?? 0,
        now,
      }),
    [tasks, runs, insights, overview, maxWorkersSetting, now],
  );
  const win = useMemo(
    () =>
      layout === "worker"
        ? windowFor(zoom, worker.earliest, now, WORKER_PAD)
        : timeWindow(zoom, rows, now),
    [layout, zoom, worker.earliest, rows, now],
  );
  const { active: activeRows, idle: idleRows } = useMemo(() => splitIdleRows(rows, win), [rows, win]);
  const ticks = useMemo(() => axisTicks(win), [win]);
  const liveWorkspaces = useMemo(() => new Set(workspaces.map((w) => w.id)), [workspaces]);
  const shown = activeRows.slice(0, limit);
  const nowPct = percentAt(now, win);

  const openRun = (run: FactoryRun) => {
    if (!run.workspace_id || !liveWorkspaces.has(run.workspace_id)) return;
    const s = useAppStore.getState();
    s.selectWorkspace(run.workspace_id);
    if (run.chat_session_id) {
      s.selectSession(run.workspace_id, run.chat_session_id);
      void restoreSessionIfArchived(run.workspace_id, run.chat_session_id);
    }
  };

  const describe = (seg: TrackSegment) => {
    const run = seg.run;
    const parts = [
      t(`role_kind.${run.role_kind}`),
      agentLabel(run.backend_id, run.model, backends, t("card.default_agent")),
      fmt.duration(seg.end - seg.start),
      t("tracks.cost", { cost: fmt.cost(seg.usage) }),
      t(`run_status.${run.status}`),
    ];
    if (seg.verdict) parts.push(t(`verdict.${seg.verdict}`));
    if (seg.fixRound) parts.push(t("tracks.fix_round", { count: seg.fixRound }));
    return parts.join(" · ");
  };

  const renderRow = (row: TrackRow) => {
    const height = row.lanes * LANE_PX;
    return (
      <li key={row.task.id} className={styles.row} data-task-id={row.task.id}>
        <span className={styles.rowLabel} title={row.task.title}>
          {row.task.title}
          <span className={styles.rowStage}>{t(`stage.${row.task.stage}`)}</span>
        </span>
        <div className={styles.track} style={{ height }}>
          {row.spans
            .filter((sp) => inWindow(sp.start, sp.end, win))
            .map((sp, i) => {
              const left = percentAt(sp.start, win);
              const width = Math.max(0.4, percentAt(sp.end, win) - left);
              const label = sp.kind === "attention" ? t("tracks.attention") : t("tracks.waiting_on_you");
              return (
                <span
                  key={`${sp.kind}-${i}`}
                  className={`${styles.span} ${sp.kind === "attention" ? styles.spanAttention : styles.spanWaiting}`}
                  style={{ left: `${left}%`, width: `${width}%` }}
                  data-span={sp.kind}
                  title={sp.label ? `${label}: ${sp.label}` : label}
                >
                  <span className={styles.spanText}>{sp.kind === "attention" ? "!" : t("tracks.you")}</span>
                </span>
              );
            })}
          {row.segments
            .filter((seg) => inWindow(seg.start, seg.end, win))
            .map((seg) => {
              const left = percentAt(seg.start, win);
              const width = Math.max(0.6, percentAt(seg.end, win) - left);
              const run = seg.run;
              const reachable = !!run.workspace_id && liveWorkspaces.has(run.workspace_id);
              // A queued run has no workspace yet; only a recorded one can be gone.
              const gone = !!run.workspace_id && !reachable;
              const description = describe(seg);
              const label = [
                t(`tracks.role_short.${run.role_kind}`),
                agentLabel(run.backend_id, run.model, backends, t("card.default_agent")),
              ].join(" · ");
              return (
                <button
                  key={run.id}
                  type="button"
                  className={[
                    styles.segment,
                    styles[`segment_${run.role_kind}`],
                    seg.live && styles.segmentLive,
                    seg.queued && styles.segmentQueued,
                    !reachable && styles.segmentGone,
                  ]
                    .filter(Boolean)
                    .join(" ")}
                  style={{ left: `${left}%`, width: `${width}%`, top: seg.lane * LANE_PX }}
                  data-run-id={run.id}
                  data-lane={seg.lane}
                  aria-label={gone ? `${description} · ${t("tracks.workspace_gone")}` : description}
                  aria-disabled={reachable ? undefined : true}
                  onClick={() => openRun(run)}
                  onMouseEnter={() => setHover(run.id)}
                  onMouseLeave={() => setHover((h) => (h === run.id ? null : h))}
                  onFocus={() => setHover(run.id)}
                  onBlur={() => setHover((h) => (h === run.id ? null : h))}
                >
                  <span className={styles.segmentText}>
                    {seg.fixRound ? `${t("tracks.fix_round", { count: seg.fixRound })} · ` : ""}
                    {label}
                  </span>
                </button>
              );
            })}
          {row.markers
            .filter((m) => inWindow(m.at, m.at, win))
            .map((m, i) => {
              const title =
                m.kind === "stage"
                  ? t("tracks.marker_stage", { stage: t(`stage.${m.to}`) })
                  : t("tracks.marker_verdict", { verdict: t(`verdict.${m.verdict}`) });
              const glyph = m.kind === "stage" ? "│" : m.verdict === "approve" ? "✓" : "✗";
              return (
                <span
                  key={`m-${i}`}
                  className={`${styles.marker} ${m.kind === "stage" ? styles.markerStage : styles.markerVerdict}`}
                  style={{ left: `${percentAt(m.at, win)}%` }}
                  data-marker={m.kind}
                  title={title}
                  role="img"
                  aria-label={title}
                >
                  {glyph}
                </span>
              );
            })}
          {nowPct > 0 && nowPct < 100 && (
            <span className={styles.nowLine} style={{ left: `${nowPct}%` }} aria-hidden="true" />
          )}
          {row.segments
            .filter((seg) => seg.run.id === hover)
            .map((seg) => (
              <div
                key="tip"
                className={styles.tooltip}
                role="tooltip"
                style={{ left: `${Math.min(80, percentAt(seg.start, win))}%`, top: height + 2 }}
              >
                <strong>{t(`role_kind.${seg.run.role_kind}`)}</strong>
                <span>{agentLabel(seg.run.backend_id, null, backends, t("card.default_agent"))}</span>
                {seg.run.model && <span>{t("tracks.model", { model: seg.run.model })}</span>}
                <span>{t("tracks.duration", { duration: fmt.duration(seg.end - seg.start) })}</span>
                <span>{t("tracks.cost", { cost: fmt.cost(seg.usage) })}</span>
                <span>
                  {t(`run_status.${seg.run.status}`)}
                  {seg.verdict ? ` · ${t(`verdict.${seg.verdict}`)}` : ""}
                </span>
              </div>
            ))}
        </div>
      </li>
    );
  };

  return (
    <div className={styles.pane} id={TRACKS_PANEL_ID} role="tabpanel" aria-labelledby="factory-tab-tracks">
      <div className={styles.toolbar}>
        <SegmentedControl<Layout>
          size="sm"
          aria-label={t("tracks.layout_aria")}
          value={layout}
          onChange={setLayout}
          options={[
            { value: "worker", label: t("tracks.layout.worker") },
            { value: "task", label: t("tracks.layout.task") },
          ]}
        />
        <div className={styles.zoom} role="group" aria-label={t("tracks.zoom_aria")}>
          {ZOOM_PRESETS.map((z) => (
            <button
              key={z}
              type="button"
              className={styles.zoomBtn}
              aria-pressed={zoom === z}
              onClick={() => setZoom(z)}
            >
              {t(`tracks.zoom.${z}`)}
            </button>
          ))}
        </div>
        <ul className={styles.legend} aria-label={t("tracks.legend_aria")}>
          {layout === "worker" ? (
            <>
              <li>
                <i className={`${styles.swatch} ${styles.swatchFinished}`} aria-hidden="true" />
                {t("tracks.legend_finished")}
              </li>
              <li>
                <i className={`${styles.swatch} ${styles.swatchRunning}`} aria-hidden="true" />
                {t("tracks.legend_running")}
              </li>
              <li>
                <i className={`${styles.swatch} ${styles.swatchStalled}`} aria-hidden="true" />
                {t("tracks.legend_stalled")}
              </li>
              <li>
                <i className={`${styles.swatch} ${styles.swatchWaiting}`} aria-hidden="true" />
                {t("tracks.legend_waiting")}
              </li>
              <li>
                <i className={`${styles.swatch} ${styles.swatchNext}`} aria-hidden="true" />
                {t("tracks.legend_next")}
              </li>
            </>
          ) : (
            <>
              {(["implement", "review", "merge_review", "fix"] as const).map((k) => (
                <li key={k}>
                  <i className={`${styles.swatch} ${styles[`segment_${k}`]}`} aria-hidden="true" />
                  {t(`tracks.role_short.${k}`)} = {t(`role_kind.${k}`)}
                </li>
              ))}
              <li>
                <i className={`${styles.swatch} ${styles.spanAttention}`} aria-hidden="true" />! = {t("tracks.attention")}
              </li>
              <li>
                <i className={`${styles.swatch} ${styles.spanWaiting}`} aria-hidden="true" />
                {t("tracks.you")} = {t("tracks.waiting_on_you")}
              </li>
              <li>│ = {t("tracks.legend_stage")}</li>
              <li>✓ ✗ = {t("tracks.legend_verdict")}</li>
            </>
          )}
        </ul>
      </div>

      <div className={styles.scroll}>
        {insightsError && (
          <div className={styles.error} role="alert">
            <span>{t("tracks.load_error", { message: insightsError })}</span>
            <button
              type="button"
              className={styles.zoomBtn}
              onClick={() => void useAppStore.getState().loadFactoryInsights(factoryId)}
            >
              {t("board.retry")}
            </button>
          </div>
        )}
        {!insights && !insightsError && (
          <p className={styles.notice} role="status">
            {t("loading")}
          </p>
        )}
        {rows.length === 0 ? (
          <p className={styles.notice}>{t("tracks.empty")}</p>
        ) : (
          <>
            <div className={styles.axis} aria-hidden="true">
              <span />
              <div className={styles.axisTrack}>
                {ticks.map((tick) => (
                  <span key={tick} className={styles.tick} style={{ left: `${percentAt(tick, win)}%` }}>
                    {fmt.clock(tick, win.end - win.start)}
                  </span>
                ))}
                {nowPct > 0 && nowPct < 100 && (
                  <span className={styles.nowLabel} style={{ left: `${nowPct}%` }}>
                    {t("tracks.now")}
                  </span>
                )}
              </div>
            </div>
            {layout === "worker" && unavailable && (
              <p className={styles.notice} data-testid="lanes-unavailable">
                {t("tracks.lanes_unavailable")}
              </p>
            )}
            {layout === "worker" ? (
              <WorkerRows
                model={worker}
                win={win}
                now={now}
                backends={backends}
                canOpen={(run) => !!run.workspace_id && liveWorkspaces.has(run.workspace_id)}
                onOpenRun={openRun}
                onOpenOverview={() => useAppStore.getState().setFactoryViewTab(factoryId, "overview")}
              />
            ) : (
              <>
                <ul className={styles.rows} aria-label={t("tracks.rows_aria")}>
                  {shown.map(renderRow)}
                </ul>
                {activeRows.length > shown.length && (
                  <button type="button" className={styles.more} onClick={() => setLimit((n) => n + TRACK_ROW_PAGE)}>
                    {t("tracks.show_more", { shown: shown.length, total: activeRows.length })}
                  </button>
                )}
                {idleRows > 0 && (
                  <p className={styles.notice} data-testid="idle-tasks">
                    {t("tracks.idle_tasks", { count: idleRows })}
                  </p>
                )}
              </>
            )}
          </>
        )}
      </div>
    </div>
  );
}
