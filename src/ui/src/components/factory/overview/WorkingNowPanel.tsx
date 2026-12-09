import { AgentStatus, Icon } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import type { FactoryOverview, FactoryStatusSnapshot, FactoryTask } from "../../../types/factory";
import { agentLabel } from "../factoryModel";
import { Meter } from "../shared/Meter";
import { oneLine } from "../shared/oneLine";
import { Panel } from "../shared/Panel";
import { laneView, notRunning, stallView, tick, type LaneView } from "./overviewModel";
import { StallControls } from "./StallControls";
import { useOverviewFormat } from "./useOverviewFormat";
import { TaskTitleLink } from "./TaskTitleLink";
import styles from "./FactoryOverview.module.css";

const NO_TASKS: FactoryTask[] = [];

interface WorkingNowPanelProps {
  factoryId: string;
  overview: FactoryOverview;
  snapshot: FactoryStatusSnapshot | undefined;
  fetchedAt: number;
  now: number;
  onChanged: () => void;
}

/** One lane per worker slot (a free slot is a quiet row), then the stalls that have no lane, then the queue. */
export function WorkingNowPanel({ factoryId, overview, snapshot, fetchedAt, now, onChanged }: WorkingNowPanelProps) {
  const { t, dur } = useOverviewFormat();
  const tasks = useAppStore((s) => s.tasksByFactory[factoryId]) ?? NO_TASKS;
  const titleOf = (id: string) => tasks.find((x) => x.id === id)?.title ?? null;
  const lanes = overview.lanes.map((lane) => laneView(lane, overview.needs_you, titleOf));
  const laneTasks = new Set(lanes.flatMap((l) => (l.taskId ? [l.taskId] : [])));
  const idle = notRunning(snapshot, laneTasks);
  const queued = overview.up_next.filter((n) => n.waits_on.kind === "slot");
  // The header counts workers (what max_workers limits), not occupied lanes.
  const count = t("working.count", { busy: overview.workers_busy, max: overview.max_workers });
  return (
    <Panel
      title={t("working.title")}
      titleId="overview-working-title"
      glyph={<AgentStatus state={overview.workers_busy > 0 ? "running" : "idle"} decorative />}
      count={count}
      note={t("working.note")}
    >
      <ul className={styles.lanes}>
        {lanes.map((lane) =>
          lane.free ? (
            <li key={`slot-${lane.slot}`} className={`${styles.lane} ${styles.laneFree}`} data-slot={lane.slot}>
              <span className={`${styles.slot} ${styles.mono}`}>{lane.slot}</span>
              <AgentStatus state="idle" size="2x" decorative />
              <span className={styles.dim}>{t("working.free")}</span>
            </li>
          ) : (
            <LaneRow
              key={`slot-${lane.slot}`}
              factoryId={factoryId}
              lane={lane}
              elapsed={dur(tick(lane.ageSeconds, fetchedAt, now))}
              titleOf={titleOf}
              onChanged={onChanged}
            />
          ),
        )}
      </ul>
      {idle.length > 0 && (
        <div className={styles.group}>
          <h4 className={styles.groupTitle}>{t("working.not_running")}</h4>
          <ul className={styles.lanes}>
            {idle.map(({ task, stall }) => (
              <li key={task.id} className={styles.lane} data-task-id={task.id}>
                <span className={styles.slot} />
                <AgentStatus state="stopped" size="2x" decorative />
                <div className={styles.laneMain}>
                  <div className={styles.laneTitle}>
                    <strong>
                      <TaskTitleLink factoryId={factoryId} taskId={task.id}>
                        {task.title}
                      </TaskTitleLink>
                    </strong>
                  </div>
                  <StallLine
                    factoryId={factoryId}
                    stall={stall}
                    runId={null}
                    workspaceId={task.workspace_id}
                    sessionId={null}
                    titleOf={titleOf}
                    onChanged={onChanged}
                  />
                </div>
              </li>
            ))}
          </ul>
        </div>
      )}
      {queued.map((n) => (
        <div key={n.task_id} className={styles.queued} data-queued={n.task_id}>
          <Icon name="history" size={14} />
          <span>{t("working.queued", { title: n.title })}</span>
        </div>
      ))}
    </Panel>
  );
}

interface StallLineProps {
  factoryId: string;
  stall: NonNullable<LaneView["stall"]>;
  runId: string | null;
  workspaceId: string | null;
  sessionId: string | null;
  titleOf: (id: string) => string | null;
  onChanged: () => void;
}

/** The amber line: what looks wrong, in a sentence, and the stall's actions. */
function StallLine({ factoryId, stall, runId, workspaceId, sessionId, titleOf, onChanged }: StallLineProps) {
  const { msg } = useOverviewFormat();
  const view = stallView(stall, titleOf);
  return (
    <div className={styles.stallRow} data-stall-cause={stall.cause}>
      <div className={styles.stallLine} role="status">
        <Icon name="warning" size={14} />
        <span>{msg(view.msg, { durations: view.durations, texts: view.texts })}</span>
      </div>
      <StallControls
        factoryId={factoryId}
        stall={stall}
        runId={runId}
        workspaceId={workspaceId}
        sessionId={sessionId}
        onDone={onChanged}
      />
    </div>
  );
}

interface LaneRowProps {
  factoryId: string;
  lane: LaneView;
  elapsed: string;
  titleOf: (id: string) => string | null;
  onChanged: () => void;
}

function LaneRow({ factoryId, lane, elapsed, titleOf, onChanged }: LaneRowProps) {
  const { t, usd } = useOverviewFormat();
  const backends = useAppStore((s) => s.agentBackends);
  // The live last action: the newest tool the lane's session reported.
  const last = useAppStore((s) => (lane.chatSessionId ? s.toolActivities[lane.chatSessionId] : undefined));
  const latest = last && last.length > 0 ? last[last.length - 1] : null;
  const action = latest ? oneLine([latest.toolName, latest.summary].filter(Boolean).join(" ")) : null;
  const agent = agentLabel(lane.agentParts.backend, lane.agentParts.model, backends, "");
  const role =
    lane.reviewRound != null ? t("working.review_round", { round: lane.reviewRound }) : lane.roleLabel;
  return (
    <li className={styles.lane} data-slot={lane.slot} data-run-id={lane.runId} data-lane-state={lane.state}>
      <span className={`${styles.slot} ${styles.mono}`}>{lane.slot}</span>
      <AgentStatus state={lane.state} size="2x" />
      <div className={styles.laneMain}>
        <div className={styles.laneTitle}>
          <strong>
            <TaskTitleLink factoryId={factoryId} taskId={lane.taskId}>
              {lane.title}
            </TaskTitleLink>
          </strong>
          <span className={styles.chip}>{role}</span>
          {agent && <span className={`${styles.mono} ${styles.dim}`}>{agent}</span>}
        </div>
        {lane.asked ? (
          <div className={`${styles.laneAction} ${styles.asked}`}>
            {lane.asked.text ? t("working.asked", { question: lane.asked.text }) : t("working.paused")}
          </div>
        ) : (
          action && (
            <div className={`${styles.laneAction} ${styles.laneActionLine} ${styles.mono}`} title={action}>
              {action}
            </div>
          )
        )}
        {lane.stall && (
          <StallLine
            factoryId={factoryId}
            stall={lane.stall}
            runId={lane.runId}
            workspaceId={lane.workspaceId}
            sessionId={lane.chatSessionId}
            titleOf={titleOf}
            onChanged={onChanged}
          />
        )}
      </div>
      <div className={styles.laneRight}>
        <span className={styles.mono}>{elapsed}</span>
        {lane.acceptance && (
          <span className={styles.accept}>
            <Meter
              value={lane.acceptance.met}
              max={lane.acceptance.total}
              label={t("working.acceptance_aria", { met: lane.acceptance.met, total: lane.acceptance.total })}
              className={styles.laneMeter}
            />
            <span className={`${styles.mono} ${styles.dim}`}>
              {lane.acceptance.met}/{lane.acceptance.total}
            </span>
          </span>
        )}
        {lane.cost != null && <span className={`${styles.mono} ${styles.dim}`}>{usd(lane.cost)}</span>}
      </div>
    </li>
  );
}
