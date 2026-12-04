import {
  Archive,
  Copy,
  FolderOpen,
  Mail,
  Moon,
  Pencil,
  RotateCcw,
  Sun,
  Terminal,
  Trash2,
} from "lucide-react";
import type { ContextMenuItem } from "../shared/ContextMenu";
import type { TFunction } from "i18next";
import type { WorkspaceStatus } from "../../types/workspace";

export interface WorkspaceContextMenuLabels {
  renameWorkspace: string;
  markAsUnread: string;
  sleepWorkspace: string;
  wakeWorkspace: string;
  openInFileManager: string;
  openInTerminal: string;
  copyWorkingDirectory: string;
  copyClaudeSessionId: string;
  archiveWorkspace: string;
  restoreWorkspace: string;
  deleteWorkspace: string;
}

export interface WorkspaceContextMenuTarget {
  status: WorkspaceStatus;
  worktreePath: string | null;
  remote: boolean;
  /** Absent on rows from a paired server that predates sleep. */
  sleeping?: boolean;
}

export interface WorkspaceContextMenuCallbacks {
  rename?: () => void;
  markAsUnread: () => void;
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
        icon: <Mail size={14} aria-hidden="true" />,
        onSelect: callbacks.markAsUnread,
      },
    ];
    if (target.status === "Active" && callbacks.archive) {
      items.push({ type: "separator" });
      items.push({
        label: labels.archiveWorkspace,
        icon: <Archive size={14} aria-hidden="true" />,
        onSelect: callbacks.archive,
      });
    }
    return items;
  }

  const hasWorktree = target.worktreePath !== null;
  return [
    {
      label: labels.renameWorkspace,
      icon: <Pencil size={14} aria-hidden="true" />,
      onSelect: callbacks.rename ?? (() => {}),
      disabled: !callbacks.rename,
    },
    {
      label: labels.markAsUnread,
      icon: <Mail size={14} aria-hidden="true" />,
      onSelect: callbacks.markAsUnread,
    },
    ...sleepItems(target, labels, callbacks, hasWorktree),
    { type: "separator" },
    {
      label: labels.openInFileManager,
      icon: <FolderOpen size={14} aria-hidden="true" />,
      onSelect: callbacks.openInFileManager ?? (() => {}),
      disabled: !hasWorktree || !callbacks.openInFileManager,
    },
    {
      label: labels.openInTerminal,
      icon: <Terminal size={14} aria-hidden="true" />,
      onSelect: callbacks.openInTerminal ?? (() => {}),
      disabled: !hasWorktree || !callbacks.openInTerminal,
    },
    {
      label: labels.copyWorkingDirectory,
      icon: <Copy size={14} aria-hidden="true" />,
      onSelect: callbacks.copyWorkingDirectory ?? (() => {}),
      disabled: !hasWorktree || !callbacks.copyWorkingDirectory,
    },
    {
      label: labels.copyClaudeSessionId,
      icon: <Copy size={14} aria-hidden="true" />,
      onSelect: callbacks.copyClaudeSessionId ?? (() => {}),
      disabled: !callbacks.copyClaudeSessionId,
    },
    { type: "separator" },
    ...(target.status === "Active"
      ? [
          {
            label: labels.archiveWorkspace,
            icon: <Archive size={14} aria-hidden="true" />,
            onSelect: callbacks.archive ?? (() => {}),
            disabled: !callbacks.archive,
          } satisfies ContextMenuItem,
        ]
      : [
          {
            label: labels.restoreWorkspace,
            icon: <RotateCcw size={14} aria-hidden="true" />,
            onSelect: callbacks.restore ?? (() => {}),
            disabled: !callbacks.restore,
          } satisfies ContextMenuItem,
          {
            label: labels.deleteWorkspace,
            icon: <Trash2 size={14} aria-hidden="true" />,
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
            icon: <Sun size={14} aria-hidden="true" />,
            onSelect: callbacks.wake,
          },
        ]
      : [];
  }
  return callbacks.sleep
    ? [
        {
          label: labels.sleepWorkspace,
          icon: <Moon size={14} aria-hidden="true" />,
          onSelect: callbacks.sleep,
        },
      ]
    : [];
}

export function workspaceContextMenuLabels(t: TFunction<"sidebar">): WorkspaceContextMenuLabels {
  return {
    renameWorkspace: t("context_rename_workspace"),
    markAsUnread: t("context_mark_as_unread"),
    sleepWorkspace: t("context_sleep_workspace"),
    wakeWorkspace: t("context_wake_workspace"),
    openInFileManager: t("context_open_in_file_manager"),
    openInTerminal: t("context_open_in_terminal"),
    copyWorkingDirectory: t("context_copy_working_directory"),
    copyClaudeSessionId: t("context_copy_claude_session_id"),
    archiveWorkspace: t("archive_workspace"),
    restoreWorkspace: t("restore_workspace"),
    deleteWorkspace: t("delete_workspace"),
  };
}
