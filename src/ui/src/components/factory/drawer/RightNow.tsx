import { oneLine } from "../shared/oneLine";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  FactoryRun,
  LaneRun,
  ReviewRoundDetail,
  RoundReviewer,
  RunSummary,
  StallInfo,
  TaskStory,
} from "../../../types/factory";
import { AgentStatus, Icon } from "../../ui";
import { agentLabel } from "../factoryModel";
import { StallControls } from "../overview/StallControls";
import { stallView } from "../overview/overviewModel";
import { useOverviewFormat } from "../overview/useOverviewFormat";
import { parseTime } from "../tracks/tracksModel";
import { runAgentState } from "../shared/runAgentState";
import { ReviewLoopAsk } from "./ReviewLoopAsk";
import { liveReport, runningRound, waitingRound } from "./roundsModel";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

const NO_ACTIVITIES: never[] = [];

/** The amber line for a stall, with its actions: the Overview's wording and components. */
export function DrawerStallLine({
  factoryId,
  stall,
  runId,
  workspaceId,
  sessionId,
  titleOf,
  onChanged,
}: {
  factoryId: string;
  stall: StallInfo;
  runId: string | null;
  workspaceId: string | null;
  sessionId: string | null;
  titleOf: (taskId: string) => string | null;
  onChanged: () => void;
}) {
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

function ReviewerLine({ reviewer, run, now }: { reviewer: RoundReviewer; run: FactoryRun | null; now: number }) {
  const { t, tfd, dur } = useDrawerFormat();
  const sessionId = run?.chat_session_id ?? null;
  const activities = useAppStore((s) => (sessionId ? s.toolActivities[sessionId] : undefined)) ?? NO_ACTIVITIES;
  const latest = activities.length > 0 ? activities[activities.length - 1] : null;
  const action = latest ? oneLine([latest.toolName, latest.summary].filter(Boolean).join(" ")) : null;
  // A round in flight has no verdicts yet: a finished member's report is on its run.
  const reported = reviewer.verdict
    ? { verdict: reviewer.verdict, blocking: reviewer.blocking }
    : run?.status === "completed"
      ? liveReport(run.report)
      : null;
  let text: string;
  if (reported?.verdict) {
    text = t("right_now.reviewer_reported", {
      verdict: tfd(`verdict.${reported.verdict}`),
      blocking: reported.blocking,
    });
  } else if (run?.status === "completed") {
    text = t("right_now.reviewer_failed");
  } else if (run && (run.status === "failed" || run.status === "stopped" || run.status === "timed_out")) {
    text = t("right_now.reviewer_failed");
  } else {
    const started = parseTime(run?.started_at ?? run?.created_at);
    const elapsed = started != null ? dur((now - started) / 1000) : null;
    text = t(action ? "right_now.reviewer_reading_action" : "right_now.reviewer_reading", {
      action: action ?? "",
      elapsed: elapsed ?? "",
    });
  }
  return (
    <li data-reviewer={reviewer.label} className={styles.oneLine} title={text}>
      <span className={styles.mono}>{reviewer.label}</span> · {text}
    </li>
  );
}

interface RightNowProps {
  factoryId: string;
  taskId: string;
  taskTitle: string;
  workspaceId: string | null;
  story: TaskStory | null;
  rounds: readonly ReviewRoundDetail[];
  runs: readonly FactoryRun[];
  /** The snapshot's active runs of this task, for when the story could not be read. */
  activeRuns: readonly RunSummary[];
  /** The task's own stall from the snapshot. */
  stall: StallInfo | null;
  backends: readonly { id: string; label: string }[];
  titleOf: (taskId: string) => string | null;
  now: number;
  onChanged: () => void;
}

/**
 * What is happening to the task now: the loop's question when it waits on you,
 * then each active run (a review panel lists its reviewers, with the live last
 * action), the stall with its actions, or, when nothing runs, what the task
 * waits on.
 */
export function RightNow({
  factoryId,
  taskId,
  taskTitle,
  workspaceId,
  story,
  rounds,
  runs,
  activeRuns,
  stall,
  backends,
  titleOf,
  now,
  onChanged,
}: RightNowProps) {
  const { t, td, tfd, dur } = useDrawerFormat();
  const waiting = waitingRound(rounds);
  const live = runningRound(rounds);
  const lanes: LaneRun[] = story?.right_now ?? [];
  const runById = new Map(runs.map((r) => [r.id, r]));
  const shownStall = new Set(lanes.flatMap((l) => (l.stall ? [l.stall.cause] : [])));
  const taskStall = stall && !shownStall.has(stall.cause) ? stall : null;
  const idle = lanes.length === 0 && (story != null || activeRuns.length === 0) && !waiting && !taskStall;

  return (
    <section className={styles.section} aria-label={t("right_now.title")} data-section="right-now">
      <h4 className={styles.sectionTitle}>{t("right_now.title")}</h4>
      {waiting && (
        <ReviewLoopAsk
          key={waiting.round}
          factoryId={factoryId}
          taskId={taskId}
          taskTitle={taskTitle}
          waiting={waiting}
          rounds={rounds}
          onChanged={onChanged}
        />
      )}
      {(lanes.length > 0 || (story == null && activeRuns.length > 0)) && (
        <ul className={styles.nowList}>
          {lanes.map((lane) => {
            const isReview = lane.role_kind === "review" || lane.role_kind === "merge_review" || lane.review_round != null;
            const panel = isReview && live ? live.reviewers : [];
            const agent = agentLabel(lane.backend_id, lane.model, backends, "");
            return (
              <li key={lane.run_id} className={styles.nowCard} data-lane-run={lane.run_id}>
                <AgentStatus state={runAgentState(lane)} size="2x" />
                <div className={styles.nowBody}>
                  <div className={styles.nowTitle}>
                    <strong>
                      {lane.review_round != null
                        ? t("right_now.review_round", { round: lane.review_round })
                        : lane.role_label}
                    </strong>
                    {lane.review && lane.review.reviewers > 1 && (
                      <span className={styles.dim}>{t("right_now.reviewers", { count: lane.review.reviewers })}</span>
                    )}
                    {agent && <span className={`${styles.mono} ${styles.dim}`}>{agent}</span>}
                    <span className={`${styles.mono} ${styles.faint}`}>{dur(lane.age_seconds)}</span>
                  </div>
                  {panel.length > 0 ? (
                    <ul className={styles.reviewers}>
                      {panel.map((r) => (
                        <ReviewerLine
                          key={r.run_id ?? r.label}
                          reviewer={r}
                          run={r.run_id ? (runById.get(r.run_id) ?? null) : null}
                          now={now}
                        />
                      ))}
                    </ul>
                  ) : (
                    lane.review && (
                      <div className={styles.note}>
                        {t("right_now.panel_summary", {
                          reported: lane.review.reported,
                          reviewers: lane.review.reviewers,
                          reading: lane.review.reading,
                        })}
                      </div>
                    )
                  )}
                  {lane.stall && (
                    <DrawerStallLine
                      factoryId={factoryId}
                      stall={lane.stall}
                      runId={lane.run_id}
                      workspaceId={lane.workspace_id}
                      sessionId={lane.chat_session_id}
                      titleOf={titleOf}
                      onChanged={onChanged}
                    />
                  )}
                </div>
              </li>
            );
          })}
          {story == null &&
            activeRuns.map((run) => (
              <li key={run.id} className={styles.nowCard} data-lane-run={run.id}>
                <AgentStatus state={runAgentState(run)} size="2x" />
                <div className={styles.nowBody}>
                  <div className={styles.nowTitle}>
                    <strong>{tfd(`role_kind.${run.role_kind}`)}</strong>
                    <span className={`${styles.mono} ${styles.dim}`}>{agentLabel(run.backend_id, run.model, backends, "")}</span>
                    <span className={`${styles.mono} ${styles.faint}`}>{dur(run.age_seconds)}</span>
                  </div>
                </div>
              </li>
            ))}
        </ul>
      )}
      {taskStall && (
        <DrawerStallLine
          factoryId={factoryId}
          stall={taskStall}
          runId={taskStall.detail.run_id}
          workspaceId={workspaceId}
          sessionId={taskStall.detail.session_id}
          titleOf={titleOf}
          onChanged={onChanged}
        />
      )}
      {idle && (
        <p className={styles.note} data-idle>
          {story ? td(`right_now.wait_${story.next.kind}`) : t("right_now.idle")}
        </p>
      )}
    </section>
  );
}
