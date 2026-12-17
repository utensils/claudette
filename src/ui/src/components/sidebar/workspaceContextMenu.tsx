import { Icon } from "../ui";
import type { ContextMenuItem } from "../shared/ContextMenu";
import type { TFunction } from "i18next";
import type { WorkspaceStatus } from "../../types/workspace";
import type { NextRunMenuInfo } from "../../utils/nextRunDisplay";

export interface WorkspaceContextMenuLabels {
  renameWorkspace: string;
  markAsUnread: string;
  sleepWorkspace: string;
  wakeWorkspace: string;
  /** "Wakes at 09:00 for Triage new issues": the Sleep item's second line. */
  sleepWakesAt: (when: string, task: string) => string;
  /** "Next run · Today 09:00". */
  nextRun: (when: string) => string;
  openInFileManager: string;
  openInTerminal: string;
  copyWorkingDirectory: string;
  copyClaudeSessionId: string;
  archiveWorkspace: string;
  /** Archive's label when archiving also deletes the branch (setting on). */
  archiveWorkspaceAndBranch: string;
  restoreWorkspace: string;
  deleteWorkspace: string;
  /** "Delete…" on an active workspace: a confirmation follows. */
  deleteActiveWorkspace: string;
}

export interface WorkspaceContextMenuTarget {
  status: WorkspaceStatus;
  worktreePath: string | null;
  remote: boolean;
  /** Absent on rows from a paired server that predates sleep. */
  sleeping?: boolean;
  /** "Delete branch on archive" is on: Archive names that cost. */
  archiveDeletesBranch?: boolean;
  /** The workspace's soonest scheduled run, when it has one. */
  nextRun?: NextRunMenuInfo | null;
}

export interface WorkspaceContextMenuCallbacks {
  rename?: () => void;
  /** Tooltip for the disabled Rename item when `rename` is absent. */
  renameDisabledReason?: string;
  markAsUnread: () => void;
  /** Opens the next run's task in Schedules. Offered with `target.nextRun`. */
  openNextRun?: () => void;
  /** Sleep and wake are offered only when the caller wires them (local
   *  workspaces), and only for an active workspace with a worktree. */
  sleep?: () => void | Promise<void>;
  wake?: () => void | Promise<void>;
  openInFileManager?: () => void | Promise<void>;
  openInTerminal?: () => void | Promise<void>;
  copyWorkingDirectory?: () => void | Promise<void>;
  copyClaudeSessionId?: () => void | Promise<void>;
  archive?: () => void | Promise<void>;
  restore?: () => void | Promise<void>;
  delete?: () => void | Promise<void>;
}

export function buildWorkspaceContextMenuItems(
  target: WorkspaceContextMenuTarget,
  labels: WorkspaceContextMenuLabels,
  callbacks: WorkspaceContextMenuCallbacks,
): ContextMenuItem[] {
  if (target.remote) {
    const items: ContextMenuItem[] = [
      {
        label: labels.markAsUnread,
        icon: <Icon name="mail" size={16} />,
        onSelect: callbacks.markAsUnread,
      },
    ];
    if (target.status === "Active" && callbacks.archive) {
      items.push({ type: "separator" });
      items.push({
        label: labels.archiveWorkspace,
        icon: <Icon name="archive" size={16} />,
        onSelect: callbacks.archive,
      });
    }
    return items;
  }

  const hasWorktree = target.worktreePath !== null;
  return [
    {
      label: labels.renameWorkspace,
      icon: <Icon name="edit" size={16} />,
      onSelect: callbacks.rename ?? (() => {}),
      disabled: !callbacks.rename,
      disabledReason: callbacks.rename ? undefined : callbacks.renameDisabledReason,
    },
    {
      label: labels.markAsUnread,
      icon: <Icon name="mail" size={16} />,
      onSelect: callbacks.markAsUnread,
    },
    ...sleepItems(target, labels, callbacks, hasWorktree),
    ...nextRunItems(target, labels, callbacks),
    { type: "separator" },
    {
      label: labels.openInFileManager,
      icon: <Icon name="folder-open" size={16} />,
      onSelect: callbacks.openInFileManager ?? (() => {}),
      disabled: !hasWorktree || !callbacks.openInFileManager,
    },
    {
      label: labels.openInTerminal,
      icon: <Icon name="terminal" size={16} />,
      onSelect: callbacks.openInTerminal ?? (() => {}),
      disabled: !hasWorktree || !callbacks.openInTerminal,
    },
    {
      label: labels.copyWorkingDirectory,
      icon: <Icon name="copy" size={16} />,
      onSelect: callbacks.copyWorkingDirectory ?? (() => {}),
      disabled: !hasWorktree || !callbacks.copyWorkingDirectory,
    },
    {
      label: labels.copyClaudeSessionId,
      icon: <Icon name="copy" size={16} />,
      onSelect: callbacks.copyClaudeSessionId ?? (() => {}),
      disabled: !callbacks.copyClaudeSessionId,
    },
    { type: "separator" },
    ...(target.status === "Active"
      ? [
          {
            // Archive can be undone (Restore), so it stays neutral. With
            // "Delete branch on archive" on it can't: the branch is
            // force-deleted and the workspace removed for good, so the
            // label names that and the item turns red.
            label: target.archiveDeletesBranch
              ? labels.archiveWorkspaceAndBranch
              : labels.archiveWorkspace,
            icon: <Icon name="archive" size={16} />,
            onSelect: callbacks.archive ?? (() => {}),
            disabled: !callbacks.archive,
            variant: target.archiveDeletesBranch ? "danger" : "default",
          } satisfies ContextMenuItem,
          ...(callbacks.delete
            ? [
                { type: "separator" } satisfies ContextMenuItem,
                {
                  // The one red item: it can't be undone, and it always
                  // goes through the delete confirmation.
                  label: labels.deleteActiveWorkspace,
                  icon: <Icon name="delete" size={16} />,
                  onSelect: callbacks.delete,
                  variant: "danger",
                } satisfies ContextMenuItem,
              ]
            : []),
        ]
      : [
          {
            label: labels.restoreWorkspace,
            icon: <Icon name="reset" size={16} />,
            onSelect: callbacks.restore ?? (() => {}),
            disabled: !callbacks.restore,
          } satisfies ContextMenuItem,
          {
            label: labels.deleteWorkspace,
            icon: <Icon name="delete" size={16} />,
            onSelect: callbacks.delete ?? (() => {}),
            disabled: !callbacks.delete,
            variant: "danger",
          } satisfies ContextMenuItem,
        ]),
  ];
}

function sleepItems(
  target: WorkspaceContextMenuTarget,
  labels: WorkspaceContextMenuLabels,
  callbacks: WorkspaceContextMenuCallbacks,
  hasWorktree: boolean,
): ContextMenuItem[] {
  if (target.status !== "Active" || !hasWorktree) return [];
  if (target.sleeping) {
    return callbacks.wake
      ? [
          {
            label: labels.wakeWorkspace,
            icon: <Icon name="wake" size={16} />,
            onSelect: callbacks.wake,
          },
        ]
      : [];
  }
  return callbacks.sleep
    ? [
        {
          label: labels.sleepWorkspace,
          icon: <Icon name="sleep" size={16} />,
          onSelect: callbacks.sleep,
          description: target.nextRun
            ? labels.sleepWakesAt(target.nextRun.wakesWhen, target.nextRun.taskTitle)
            : undefined,
        },
      ]
    : [];
}

function nextRunItems(
  target: WorkspaceContextMenuTarget,
  labels: WorkspaceContextMenuLabels,
  callbacks: WorkspaceContextMenuCallbacks,
): ContextMenuItem[] {
  if (target.status !== "Active" || !target.nextRun || !callbacks.openNextRun) return [];
  return [
    {
      label: labels.nextRun(target.nextRun.nextWhen),
      icon: <Icon name="schedule" size={16} />,
      onSelect: callbacks.openNextRun,
    },
  ];
}

export function workspaceContextMenuLabels(t: TFunction<"sidebar">): WorkspaceContextMenuLabels {
  return {
    renameWorkspace: t("context_rename_workspace"),
    markAsUnread: t("context_mark_as_unread"),
    sleepWorkspace: t("context_sleep_workspace"),
    wakeWorkspace: t("context_wake_workspace"),
    sleepWakesAt: (when, task) => t("context_sleep_wakes_at", { when, task }),
    nextRun: (when) => t("context_next_run", { when }),
    openInFileManager: t("context_open_in_file_manager"),
    openInTerminal: t("context_open_in_terminal"),
    copyWorkingDirectory: t("context_copy_working_directory"),
    copyClaudeSessionId: t("context_copy_claude_session_id"),
    archiveWorkspace: t("archive_workspace"),
    archiveWorkspaceAndBranch: t("context_archive_and_delete_branch"),
    restoreWorkspace: t("restore_workspace"),
    deleteWorkspace: t("delete_workspace"),
    deleteActiveWorkspace: t("context_delete_workspace"),
  };
}
