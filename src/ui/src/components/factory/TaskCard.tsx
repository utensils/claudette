import type { DragEvent, KeyboardEvent, Ref } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { AgentStatus, Icon } from "../ui";
import { openUrl } from "../../services/tauri";
import type { DeliveryMode, FactoryStatus, RunSummary, TaskStage, TaskSummary } from "../../types/factory";
import { ApprovalControls } from "./ApprovalControls";
import { CardException } from "./board/CardExceptions";
import {
  NO_CARD_DATA,
  agentModel,
  cardGlyph,
  cardLine,
  exceptionLine,
  showsApproval,
  type CardData,
  type CardLine,
} from "./board/cardModel";
import { formatAge, formatUsd } from "./factoryModel";
import { Meter } from "./shared/Meter";
import { formatDuration } from "./shared/duration";
import styles from "./board/Board.module.css";

/** Backlog-only reordering: drag handlers and the move buttons. */
export interface CardReorder {
  index: number;
  count: number;
  dragging: boolean;
  dropBefore: boolean;
  onMove: (delta: -1 | 1) => void;
  onDragStart: (e: DragEvent<HTMLElement>) => void;
  onDragOver: (e: DragEvent<HTMLElement>) => void;
  onDrop: (e: DragEvent<HTMLElement>) => void;
  onDragEnd: () => void;
}

export interface TaskCardProps {
  task: TaskSummary;
  stage: TaskStage;
  /** The task's unsettled runs. */
  runs: RunSummary[];
  /** What the overview adds (waits-on, cost, acceptance, round, question). */
  data?: CardData;
  /** Last change to the task, a stand-in for "time in this stage". */
  updatedAt: string | null;
  backends: readonly { id: string; label: string }[];
  now: number;
  /** A task's title by id, for "held by <task>". */
  titleOf?: (taskId: string) => string | null;
  /** Present only for backlog cards. */
  reorder?: CardReorder;
  titleRef?: Ref<HTMLButtonElement>;
  onOpen: () => void;
  onSelectRun: (run: RunSummary) => void;
  /** Needed for Approve / Request changes and the stall actions. */
  factoryId?: string;
  /** A paused factory never shows a running glyph, whatever the snapshot lists. */
  factoryStatus?: FactoryStatus;
  deliveryMode?: DeliveryMode;
}

function lineText(
  t: TFunction<"factory">,
  locale: string,
  backends: readonly { id: string; label: string }[],
  line: CardLine,
): string {
  const agent = (run: RunSummary) => agentModel(run, backends, t("card.default_agent"));
  switch (line.kind) {
    case "run":
      // Queued says so in words, not only in the glyph's label.
      if (line.run.status === "queued") {
        return t("card.line.run_queued", {
          role: t(`role_kind.${line.run.role_kind}`),
          agent: agent(line.run),
        });
      }
      return t("card.line.run", {
        role: t(`role_kind.${line.run.role_kind}`),
        agent: agent(line.run),
        elapsed: formatDuration(line.run.age_seconds * 1000, t, locale),
      });
    case "review": {
      const parts = [
        line.round != null ? t("card.line.review_round", { round: line.round }) : t("card.line.review"),
        ...(line.reviewers != null ? [t("round.reviewers", { count: line.reviewers })] : []),
        formatDuration(line.seconds * 1000, t, locale),
      ];
      return parts.join(" · ");
    }
    case "review_queued":
      return t("card.line.review_queued");
    case "ready":
      return line.position <= 1
        ? t("card.line.ready_next")
        : t("card.line.ready_position", { position: line.position });
    case "waits_dependency":
      return t("card.line.waits_dependency", { tasks: line.titles.join(", ") });
    case "waits_lease":
      return line.holder
        ? t("card.line.waits_lease_held", { path: line.path, task: line.holder })
        : t("card.line.waits_lease", { path: line.path });
    case "waits_slot":
      return t("card.line.waits_slot");
    case "waits_owner":
      return t("card.line.waits_owner");
    case "blocked":
      return line.reason ? t("card.line.blocked", { reason: line.reason }) : t("card.blocked");
    case "approved":
      return t(line.merge ? "card.line.approved_merge" : "card.line.approved");
    case "awaiting":
      return t("approval.awaiting");
    case "fixing":
      return t(line.theirs ? "card.line.fixing_theirs" : "card.line.fixing", { agent: agent(line.run) });
    case "changes_asked":
      return t(line.theirs ? "approval.other_asked_for_changes" : "approval.you_asked_for_changes");
  }
}

/**
 * One task on the board: a glyph and title, one line (who is on it, or what
 * it waits for), exceptions on their own lines (a stall with its cause and
 * action, a worker's question, the approval links), and a muted footer.
 * Self-contained: a task, its runs and `data` in, no board state needed.
 */
export function TaskCard({
  task,
  stage,
  runs,
  data = NO_CARD_DATA,
  updatedAt,
  backends,
  now,
  titleOf,
  reorder,
  titleRef,
  onOpen,
  onSelectRun,
  factoryId,
  factoryStatus,
  deliveryMode = "per_task_pr",
}: TaskCardProps) {
  const { t, i18n } = useTranslation("factory");
  const age = updatedAt ? formatAge(updatedAt, now, i18n.language) : null;
  const lookupTitle = titleOf ?? (() => null);

  // Alt+Up / Alt+Down moves a backlog card, the keyboard twin of dragging.
  const onTitleKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!reorder || !e.altKey) return;
    if (e.key === "ArrowUp" || e.key === "ArrowDown") {
      e.preventDefault();
      reorder.onMove(e.key === "ArrowUp" ? -1 : 1);
    }
  };

  const glyph = cardGlyph(task, stage, runs, factoryStatus);
  const line = cardLine(task, stage, runs, data, deliveryMode);
  const exception = exceptionLine(task, stage, data, lookupTitle, runs);
  const lead = runs[0];
  const lineRun =
    line && (line.kind === "run" || line.kind === "fixing")
      ? line.run
      : line?.kind === "review"
        ? runs.find((r) => r.role_kind === "review" && r.workspace_id)
        : undefined;
  const otherRuns = runs.filter((r) => r.id !== lineRun?.id);
  const openRunLabel = (run: RunSummary) => t("card.open_run", { role: t(`role_kind.${run.role_kind}`) });
  const acceptance = data.acceptance && data.acceptance.total > 0 ? data.acceptance : null;

  const className = [
    styles.card,
    reorder && styles.cardDraggable,
    reorder?.dragging && styles.cardDragging,
    reorder?.dropBefore && styles.cardDropBefore,
    stage === "awaiting_approval" && task.pending_approval_action_id != null && styles.cardAsk,
  ]
    .filter(Boolean)
    .join(" ");

  const lineNode = line ? lineText(t, i18n.language, backends, line) : null;

  return (
    <li
      className={className}
      data-task-id={task.id}
      data-stage={stage}
      draggable={reorder ? true : undefined}
      onDragStart={reorder?.onDragStart}
      onDragOver={reorder?.onDragOver}
      onDrop={reorder?.onDrop}
      onDragEnd={reorder?.onDragEnd}
    >
      <div className={styles.titleRow}>
        <AgentStatus
          state={glyph}
          label={lead && glyph !== "stopped" && glyph !== "sleeping" ? t(`run_chip.${lead.status}`) : undefined}
        />
        <button
          type="button"
          ref={titleRef}
          className={styles.title}
          onClick={onOpen}
          onKeyDown={onTitleKey}
          aria-haspopup="dialog"
          aria-keyshortcuts={reorder ? "Alt+ArrowUp Alt+ArrowDown" : undefined}
        >
          {task.title}
        </button>
        {task.risk === "risky" && (
          <span className={styles.risk} title={t("risk.risky")}>
            <Icon name="warning" size={14} label={t("risk.risky")} />
          </span>
        )}
      </div>

      {lineNode &&
        (lineRun?.workspace_id ? (
          <button
            type="button"
            className={`${styles.line} ${styles.lineButton}`}
            onClick={() => onSelectRun(lineRun)}
            title={openRunLabel(lineRun)}
          >
            {lineNode}
          </button>
        ) : (
          <p className={styles.line}>{lineNode}</p>
        ))}

      {exception && (
        <CardException factoryId={factoryId} taskTitle={task.title} line={exception} onOpenTask={onOpen} />
      )}

      {factoryId && showsApproval(task) && (
        <ApprovalControls
          variant="card"
          factoryId={factoryId}
          taskId={task.id}
          taskTitle={task.title}
          actionId={task.pending_approval_action_id ?? null}
          changesRequested={task.changes_requested}
          requestedBySomeoneElse={task.changes_requested_by_someone_else}
          mergeAfterApproval={data.mergeAfterApproval}
          deliveryMode={deliveryMode}
        />
      )}

      {otherRuns.length > 0 && (
        <div className={styles.runLinks}>
          {otherRuns.map((run) =>
            run.workspace_id ? (
              <button
                key={run.id}
                type="button"
                className={styles.linkAction}
                onClick={() => onSelectRun(run)}
                title={openRunLabel(run)}
              >
                {t(`role_kind.${run.role_kind}`)} · {agentModel(run, backends, t("card.default_agent"))}
              </button>
            ) : (
              // No workspace yet (queued): nothing to open, so plain text.
              <span key={run.id}>
                {t(`role_kind.${run.role_kind}`)} · {agentModel(run, backends, t("card.default_agent"))}
              </span>
            ),
          )}
        </div>
      )}

      <div className={styles.footer}>
        {acceptance && (
          <span className={styles.acceptance}>
            <Meter
              className={styles.meter}
              value={acceptance.met}
              max={acceptance.total}
              label={t("card.acceptance_aria", { met: acceptance.met, total: acceptance.total })}
            />
            {acceptance.met}/{acceptance.total}
          </span>
        )}
        {data.costUsd != null && <span>{formatUsd(data.costUsd, i18n.language)}</span>}
        {task.pr_url && task.pr_number != null && (
          <button
            type="button"
            className={styles.footerLink}
            onClick={() => void openUrl(task.pr_url as string).catch(() => {})}
            title={task.pr_url}
          >
            {t("card.pr", { number: task.pr_number })}
          </button>
        )}
        {task.fix_rounds > 0 && <span>{t("card.fix_rounds", { count: task.fix_rounds })}</span>}
        {age && <span>{t("card.age", { age })}</span>}
        {reorder && (
          <span className={styles.reorder}>
            <button
              type="button"
              className={styles.iconBtn}
              disabled={reorder.index === 0}
              onClick={() => reorder.onMove(-1)}
              aria-label={t("card.move_up", { title: task.title })}
            >
              <Icon name="chevron-up" size={12} />
            </button>
            <button
              type="button"
              className={styles.iconBtn}
              disabled={reorder.index === reorder.count - 1}
              onClick={() => reorder.onMove(1)}
              aria-label={t("card.move_down", { title: task.title })}
            >
              <Icon name="chevron-down" size={12} />
            </button>
          </span>
        )}
      </div>
    </li>
  );
}
