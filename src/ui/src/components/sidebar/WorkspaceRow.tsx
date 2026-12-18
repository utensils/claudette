import { memo, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { isAgentBusy } from "../../utils/agentStatus";
import { agentStatusState } from "../../utils/agentStatusState";
import { workspaceHasLiveAgents } from "../../utils/liveAgentTasks";
import { nextRunAtForWorkspace } from "../../utils/workspaceNextRun";
import { upcomingTasksForWorkspace } from "../../utils/workspaceNextTasks";
import {
  buildNextRunCard,
  formatNextRun,
  formatWakesAt,
  nextRunTimeText,
} from "../../utils/nextRunDisplay";
import { useNow } from "../../hooks/useNow";
import i18n from "../../i18n";
import { useWorkspaceElapsedSeconds } from "../../hooks/useWorkspaceElapsedSeconds";
import { formatElapsedCompact } from "../../utils/format";
import { AgentStatus, Icon } from "../ui";
import { WorkspaceSleepIcon } from "./WorkspaceSleepIcon";
import { interruptPtyForeground, type ScheduledTask } from "../../services/tauri";
import { tooltipForBoundHotkey } from "../../hotkeys/display";
import { isMacHotkeyPlatform } from "../../hotkeys/platform";
import type { HotkeyActionId } from "../../hotkeys/actions";
import { WorkspaceEnvSpinner } from "./WorkspaceEnvSpinner";
import { WorkspaceScmLinkIcon } from "./WorkspaceScmLinkIcon";
import { JumpShortcutBadge } from "./JumpShortcutBadge";
import { PrTag } from "./PrTag";
import { NextRunLabel } from "./NextRunLabel";
import { resolvePrTag } from "./prTagModel";
import { workspaceRowBadge } from "./workspaceRowState";
import styles from "./Sidebar.module.css";
import rowStyles from "./WorkspaceRow.module.css";

export type WorkspacePointerPhase = "down" | "move" | "up" | "cancel";

/**
 * Callbacks a row needs from the sidebar. Every one takes the workspace id,
 * so `Sidebar` can hand the same stable object to every row and `memo` holds.
 */
export interface WorkspaceRowActions {
  onClick: (workspaceId: string, dragEnabled: boolean) => void;
  onContextMenu: (workspaceId: string, x: number, y: number) => void;
  onPointer: (
    phase: WorkspacePointerPhase,
    workspaceId: string,
    ev: ReactPointerEvent<HTMLElement>,
  ) => void;
  onStartRename: (workspaceId: string) => void;
  onRenameSubmit: (workspaceId: string, value: string) => void;
  onRenameCancel: () => void;
  onToggleCommands: (workspaceId: string) => void;
  onArchive: (workspaceId: string) => void;
  onRestore: (workspaceId: string) => void;
  onDelete: (workspaceId: string, name: string) => void;
}

export interface WorkspaceRowProps {
  workspaceId: string;
  selected: boolean;
  /** Repo grouping only: rows can be drag-reordered within their repo. */
  dragEnabled: boolean;
  /** 1..9 in status grouping, for the hold-Cmd jump badge. */
  jumpNumber?: number;
  isDragging: boolean;
  dropPlacement: "before" | "after" | null;
  renaming: boolean;
  commandsExpanded: boolean;
  actions: WorkspaceRowActions;
  /** Set for a factory worker nested under its lead: the row shows the task
   *  title and a role chip in place of the branch name. */
  child?: {
    title: string;
    chip: string;
    chipTitle?: string;
    /** The factory's run for the task is working: show the row as running
     *  even when the workspace's own agent status missed the turn. */
    running?: boolean;
  };
  /** Set for a factory's lead workspace: the row is an ordinary workspace
   *  row (status, badges, archive controls, context menu, drag) that shows
   *  the factory name with a collapse chevron and roll-up pills in place of
   *  the branch name and turn count. The name is not renamable in place. */
  lead?: { name: string; chevron: ReactNode; pills: ReactNode };
}

const NO_TASKS: readonly ScheduledTask[] = [];

function truncateCommand(cmd: string, maxLen: number): string {
  if (cmd.length <= maxLen) return cmd;
  return cmd.slice(0, maxLen - 3) + "...";
}

/**
 * One workspace in the sidebar. Selects its own workspace and
 * session-derived status by id, so a status change in one workspace
 * re-renders only that row.
 */
export const WorkspaceRow = memo(function WorkspaceRow({
  workspaceId,
  selected,
  dragEnabled,
  jumpNumber,
  isDragging,
  dropPlacement,
  renaming,
  commandsExpanded,
  actions,
  child,
  lead,
}: WorkspaceRowProps) {
  const { t } = useTranslation("sidebar");
  const { t: tc } = useTranslation("common");
  const ws = useAppStore((s) => s.workspaces.find((w) => w.id === workspaceId));
  const agentStatus = ws?.agent_status;
  // Background agents still working after the parent's turn ended.
  const backgroundAgents = useAppStore((s) => workspaceHasLiveAgents(s, workspaceId));
  // The soonest scheduled run of this workspace, as a primitive so the row
  // re-renders only when it changes (the Waiting glyph).
  const nextRunAt = useAppStore((s) => {
    const w = s.workspaces.find((x) => x.id === workspaceId);
    return w ? nextRunAtForWorkspace(s.scheduledTasks, w) : null;
  });
  // Only a row with a next run reads the task list (hover card), so a task
  // change re-renders just those rows.
  const scheduledTasks = useAppStore((s) => (nextRunAt ? s.scheduledTasks : NO_TASKS));
  const badge = useAppStore((s) =>
    workspaceRowBadge(
      s.sessionsByWorkspace[workspaceId],
      s.unreadCompletions.has(workspaceId),
      agentStatus,
      backgroundAgents,
    ),
  );
  const envPreparing = useAppStore((s) => {
    const env = s.workspaceEnvironment[workspaceId];
    return env?.status === "preparing" && env.started_at != null;
  });
  const scmSummary = useAppStore((s) => s.scmSummary[workspaceId]);
  // A primitive, so a background SCM poll that changes nothing else in
  // the detail doesn't re-render the row.
  const prNumber = useAppStore((s) => s.scmDetails[workspaceId]?.pull_request?.number);
  const commands = useAppStore((s) =>
    s.showSidebarRunningCommands ? s.workspaceTerminalCommands[workspaceId] : undefined,
  );
  const turnCount = useAppStore((s) => {
    if (!s.sidebarShowTurnCount) return 0;
    const sessionId = s.selectedSessionIdByWorkspaceId[workspaceId];
    return sessionId ? s.completedTurns[sessionId]?.length ?? 0 : 0;
  });
  const showPrTag = useAppStore((s) => s.sidebarShowPrTag);
  const showBranch = useAppStore((s) => s.sidebarShowBranch);
  const keybindings = useAppStore((s) => s.keybindings);
  const running = isAgentBusy(agentStatus) || child?.running === true;
  const elapsed = useWorkspaceElapsedSeconds(workspaceId, running);
  // The shared one-second clock, only while this row shows a next run.
  const now = useNow(nextRunAt !== null);

  if (!ws) return null;

  // A schedule's next run takes the right-edge slot (and the PR tag moves
  // into the hover card): a Waiting row says when it runs, a sleeping row
  // says when it wakes.
  const waitingRow =
    nextRunAt !== null &&
    !badge &&
    !running &&
    !ws.sleeping &&
    agentStatusState({ agentStatus: ws.agent_status, backgroundAgents, nextRunAt }) === "waiting";
  const wakingRow = nextRunAt !== null && ws.sleeping && ws.status === "Active";
  const upcoming = waitingRow || wakingRow ? upcomingTasksForWorkspace(scheduledTasks, ws) : [];
  const nextAtMs = upcoming[0]?.atMs ?? null;
  const showNextRun = nextAtMs !== null;
  const lang = i18n.language;
  const nextRunText =
    nextAtMs === null
      ? ""
      : wakingRow
        ? t("next_run_wakes", { when: formatWakesAt(nextAtMs, now, lang, { compact: true }) })
        : nextRunTimeText(formatNextRun(nextAtMs, now, lang, { compact: true }), t);
  // The spoken form carries the full time the compact one drops.
  const nextRunAria =
    nextAtMs === null
      ? ""
      : wakingRow
        ? t("next_run_wakes_aria", { when: formatWakesAt(nextAtMs, now, lang) })
        : t("next_run_aria", { when: nextRunTimeText(formatNextRun(nextAtMs, now, lang), t) });
  const prTag = showNextRun && showPrTag ? resolvePrTag(scmSummary) : null;
  const nextRunCard = showNextRun
    ? buildNextRunCard({
        t,
        lang,
        now,
        sleeping: Boolean(wakingRow),
        upcoming,
        prLine: prTag ? `${prTag.title}${prNumber !== undefined ? ` #${prNumber}` : ""}` : null,
      })
    : "";

  const jumpActionId =
    jumpNumber && jumpNumber >= 1 && jumpNumber <= 9
      ? (`global.jump-to-project-${jumpNumber}` as HotkeyActionId)
      : null;
  const jumpLabelText = jumpActionId
    ? t("jump_to_workspace", { number: jumpNumber }) ?? ""
    : "";
  // Only advertise the jump in the tooltip when the shortcut is actually
  // bound — otherwise the row would claim a hotkey the user no longer
  // has, and the badge would be missing to corroborate the lie.
  const jumpTooltip = jumpActionId && jumpLabelText
    ? tooltipForBoundHotkey(jumpLabelText, jumpActionId, keybindings, isMacHotkeyPlatform())
    : undefined;
  const rowTooltip = nextRunCard
    ? jumpTooltip
      ? `${nextRunCard}\n${jumpTooltip}`
      : nextRunCard
    : jumpTooltip;

  const commandEntries = commands ? Object.entries(commands) : [];
  const listId = `running-commands-${ws.id}`;

  return (
    <div
      data-sidebar-workspace-id={dragEnabled ? ws.id : undefined}
      data-drop-before={(dragEnabled && dropPlacement === "before") || undefined}
      data-drop-after={(dragEnabled && dropPlacement === "after") || undefined}
      data-tooltip={rowTooltip}
      data-tooltip-placement="bottom"
      className={`${styles.wsItem} ${selected ? styles.wsSelected : ""} ${badge ? styles.wsUnread : ""} ${isDragging ? styles.wsDragging : ""} ${ws.sleeping ? styles.wsSleeping : ""}${child ? ` ${styles.wsChild}` : ""}${lead ? ` ${styles.factoryHeader}` : ""}`}
      onClick={() => actions.onClick(ws.id, dragEnabled)}
      onContextMenu={(e) => {
        e.preventDefault();
        e.stopPropagation();
        actions.onContextMenu(ws.id, e.clientX, e.clientY);
      }}
      onPointerDown={dragEnabled ? (e) => actions.onPointer("down", ws.id, e) : undefined}
      onPointerMove={dragEnabled ? (e) => actions.onPointer("move", ws.id, e) : undefined}
      onPointerUp={dragEnabled ? (e) => actions.onPointer("up", ws.id, e) : undefined}
      onPointerCancel={dragEnabled ? (e) => actions.onPointer("cancel", ws.id, e) : undefined}
    >
      {lead?.chevron}
      {badge ? (
        <span
          className={rowStyles.glyph}
          title={
            badge === "ask"
              ? t("status_badge_ask_title")
              : badge === "plan"
                ? t("status_badge_plan_title")
                : t("status_badge_completed_title")
          }
        >
          <AgentStatus
            state={badge === "ask" ? "needs-you" : badge === "plan" ? "plan" : "done"}
            label={
              badge === "ask"
                ? t("status_badge_ask_aria")
                : badge === "plan"
                  ? t("status_badge_plan_aria")
                  : t("status_badge_completed_aria")
            }
          />
        </span>
      ) : envPreparing && !running ? (
        // Env-provider resolution priority: shown when this workspace
        // is currently in `preparing`, has a concrete `started_at`
        // (i.e. a `workspace_env_progress` event has actually fired
        // for it), AND the agent isn't already running. Without the
        // `started_at` gate the cascade enters this branch in the
        // window between `selectWorkspace` flipping status to
        // `"preparing"` and the first progress event landing —
        // `WorkspaceEnvSpinner` returns `null` in that window, so
        // the row's icon slot collapses to nothing and the workspace
        // briefly renders without any leading icon. Falling through
        // to the next branch keeps the normal idle/stopped icon
        // visible during the transition. Sidebar listens to
        // `workspace_env_progress` events globally so we still light
        // up here when a different workspace is selected — covers
        // PTY spawns / new chat sessions in background workspaces.
        <WorkspaceEnvSpinner workspaceId={ws.id} />
      ) : running ? (
        <span
          className={rowStyles.glyph}
          title={ws.agent_status === "Compacting" ? t("status_compacting") : t("status_running")}
        >
          <AgentStatus
            state="running"
            label={ws.agent_status === "Compacting" ? t("status_compacting") : t("status_running")}
          />
        </span>
      ) : (() => {
        if (ws.status === "Archived") {
          return (
            <span className={styles.statusIcon} title={t("status_archived_title")}>
              <Icon name="archive" size={14} style={{ color: "var(--text-dim)" }} />
            </span>
          );
        }
        if (ws.sleeping) return <WorkspaceSleepIcon />;
        // The PR is a neutral tag on the right, so the agent glyph owns
        // this slot whether or not there is a PR. Stopped and errored agents read as stopped; anything else at
        // rest is idle, unless background agents it launched are still
        // working.
        const state = agentStatusState({ agentStatus: ws.agent_status, backgroundAgents, nextRunAt });
        const label =
          state === "running"
            ? t("status_running")
            : state === "stopped"
              ? t("status_stopped")
              : state === "waiting"
                ? tc("agent_status_waiting")
                : t("status_idle");
        return (
          <span className={rowStyles.glyph} title={label}>
            <AgentStatus state={state} label={label} />
          </span>
        );
      })()}
      <div className={styles.wsInfo}>
        {renaming ? (
          <RenameInput
            initialValue={ws.name}
            onSubmit={(value) => actions.onRenameSubmit(ws.id, value)}
            onCancel={actions.onRenameCancel}
            ariaLabel={t("rename_workspace_aria")}
          />
        ) : lead ? (
          <span className={styles.wsName} title={lead.name}>
            <span className={styles.wsNameText}>{lead.name}</span>
          </span>
        ) : (
          <span
            className={styles.wsName}
            onDoubleClick={(e) => {
              e.stopPropagation();
              actions.onStartRename(ws.id);
            }}
          >
            {child ? <span className={styles.wsNameText}>{child.title || ws.name}</span> : ws.name}
          </span>
        )}
        {child ? (
          <span className={styles.wsRoleChip} title={child.chipTitle}>
            {child.chip}
          </span>
        ) : lead ? null : (
          showBranch && <span className={styles.wsBranch}>{ws.branch_name}</span>
        )}
        {commandEntries.length > 0 && (
          <>
            <button
              type="button"
              className={styles.terminalCommandSummary}
              onClick={(e) => {
                e.stopPropagation();
                actions.onToggleCommands(ws.id);
              }}
              title={commandsExpanded ? t("command_collapse") : t("command_expand")}
              aria-expanded={commandsExpanded}
              aria-controls={listId}
            >
              <span className={styles.iconWrap} aria-label={t("command_running")}>
                <Icon name="terminal" size={12} className={styles.runningIcon} />
              </span>
              <span className={styles.commandText}>
                {t("command_count_running", { count: commandEntries.length })}
              </span>
              {commandsExpanded ? (
                <Icon name="chevron-down" size={12} className={styles.commandChevron} />
              ) : (
                <Icon name="chevron-right" size={12} className={styles.commandChevron} />
              )}
            </button>
            {commandsExpanded && (
              <div id={listId} role="group" aria-label={t("command_running_commands")}>
                {commandEntries.map(([ptyId, command]) => (
                  <div key={ptyId} className={styles.terminalCommandItem}>
                    <span className={styles.commandText} title={command ?? ""}>
                      {truncateCommand(command ?? t("command_running_placeholder"), 40)}
                    </span>
                    <button
                      type="button"
                      className={styles.commandStopBtn}
                      onClick={(e) => {
                        e.stopPropagation();
                        void interruptPtyForeground(Number(ptyId)).catch((err) =>
                          console.error("[Sidebar] Failed to interrupt PTY command:", err),
                        );
                      }}
                      title={t("command_stop")}
                      aria-label={t("command_stop")}
                    >
                      <Icon name="close" size={12} />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </>
        )}
      </div>
      {lead?.pills}
      {running && (
        <span className={rowStyles.elapsed} aria-hidden="true">
          {formatElapsedCompact(elapsed)}
        </span>
      )}
      {turnCount > 0 && !lead && (
        <span
          className={styles.turnCountBadge}
          title={t("turn_count_title", { count: turnCount })}
          aria-label={t("turn_count_aria", { count: turnCount })}
        >
          <Icon name="chat" size={12} />
          <span className={styles.turnCountNumber}>{turnCount}</span>
        </span>
      )}
      {showNextRun && <NextRunLabel text={nextRunText} ariaLabel={nextRunAria} dim={Boolean(wakingRow)} />}
      {showPrTag && !showNextRun && ws.status !== "Archived" && (
        <PrTag summary={scmSummary} number={prNumber} />
      )}
      <WorkspaceScmLinkIcon workspaceId={ws.id} />
      <div className={styles.wsActions}>
        {ws.status === "Active" ? (
          <button
            className={styles.iconBtn}
            onClick={(e) => {
              e.stopPropagation();
              actions.onArchive(ws.id);
            }}
            title={t("archive_workspace")}
          >
            <Icon name="archive" size={14} />
          </button>
        ) : (
          <>
            <button
              className={styles.iconBtn}
              onClick={(e) => {
                e.stopPropagation();
                actions.onRestore(ws.id);
              }}
              title={t("restore_workspace")}
            >
              ↺
            </button>
            <button
              className={`${styles.iconBtn} ${styles.iconBtnDanger}`}
              onClick={(e) => {
                e.stopPropagation();
                actions.onDelete(ws.id, ws.name);
              }}
              title={t("delete_workspace")}
            >
              <Icon name="delete" size={14} />
            </button>
          </>
        )}
      </div>
      {jumpNumber && <JumpShortcutBadge number={jumpNumber} />}
    </div>
  );
});

function RenameInput({
  initialValue,
  onSubmit,
  onCancel,
  ariaLabel,
}: {
  initialValue: string;
  onSubmit: (value: string) => void;
  onCancel: () => void;
  ariaLabel: string;
}) {
  const [value, setValue] = useState(initialValue);
  const cancelledRef = useRef(false);
  return (
    <input
      className={styles.wsNameInput}
      value={value}
      onChange={(e) => setValue(e.target.value)}
      onBlur={() => {
        if (cancelledRef.current) {
          cancelledRef.current = false;
          return;
        }
        onSubmit(value);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter") onSubmit(value);
        if (e.key === "Escape") {
          cancelledRef.current = true;
          onCancel();
        }
      }}
      autoFocus
      onClick={(e) => e.stopPropagation()}
      onMouseDown={(e) => e.stopPropagation()}
      aria-label={ariaLabel}
    />
  );
}
