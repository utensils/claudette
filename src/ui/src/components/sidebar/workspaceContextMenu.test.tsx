import { describe, expect, it, vi } from "vitest";
import {
  buildWorkspaceContextMenuItems,
  type WorkspaceContextMenuLabels,
} from "./workspaceContextMenu";
import type { ContextMenuItem } from "../shared/ContextMenu";

const labels: WorkspaceContextMenuLabels = {
  renameWorkspace: "Rename workspace…",
  markAsUnread: "Mark as unread",
  sleepWorkspace: "Sleep",
  wakeWorkspace: "Wake",
  sleepWakesAt: (when, task) => `Wakes at ${when} for ${task}`,
  nextRun: (when) => `Next run · ${when}`,
  openInFileManager: "Open in file manager",
  openInTerminal: "Open in terminal",
  copyWorkingDirectory: "Copy working directory",
  copyClaudeSessionId: "Copy Claude session ID",
  archiveWorkspace: "Archive",
  archiveWorkspaceAndBranch: "Archive and delete branch",
  restoreWorkspace: "Restore",
  deleteWorkspace: "Delete",
  deleteActiveWorkspace: "Delete…",
};

type ActionItem = Extract<ContextMenuItem, { onSelect: unknown }>;

function actionable(items: ContextMenuItem[]): ActionItem[] {
  return items.filter(
    (item): item is ActionItem =>
      item.type !== "separator" &&
      item.type !== "submenu" &&
      item.type !== "header",
  );
}

function itemLabels(items: ContextMenuItem[]) {
  return actionable(items).map((item) => item.label);
}

describe("buildWorkspaceContextMenuItems", () => {
  it("offers Sleep on an awake active local workspace", () => {
    const noop = vi.fn();
    const sleep = vi.fn();
    const items = actionable(
      buildWorkspaceContextMenuItems(
        { status: "Active", worktreePath: "/tmp/workspace", remote: false },
        labels,
        { markAsUnread: noop, sleep, wake: noop },
      ),
    );

    expect(itemLabels(items).slice(0, 3)).toEqual([
      "Rename workspace…",
      "Mark as unread",
      "Sleep",
    ]);
    items.find((item) => item.label === "Sleep")?.onSelect();
    expect(sleep).toHaveBeenCalledOnce();
  });

  it("offers Wake instead of Sleep on a sleeping workspace", () => {
    const noop = vi.fn();
    const wake = vi.fn();
    const items = actionable(
      buildWorkspaceContextMenuItems(
        {
          status: "Active",
          worktreePath: "/tmp/workspace",
          remote: false,
          sleeping: true,
        },
        labels,
        { markAsUnread: noop, sleep: noop, wake },
      ),
    );

    expect(itemLabels(items)).toContain("Wake");
    expect(itemLabels(items)).not.toContain("Sleep");
    items.find((item) => item.label === "Wake")?.onSelect();
    expect(wake).toHaveBeenCalledOnce();
  });

  it("omits Sleep for archived workspaces and rows without a worktree", () => {
    const noop = vi.fn();
    const callbacks = { markAsUnread: noop, sleep: noop, wake: noop };
    const archived = buildWorkspaceContextMenuItems(
      { status: "Archived", worktreePath: null, remote: false },
      labels,
      callbacks,
    );
    const noWorktree = buildWorkspaceContextMenuItems(
      { status: "Active", worktreePath: null, remote: false },
      labels,
      callbacks,
    );

    expect(itemLabels(archived)).not.toContain("Sleep");
    expect(itemLabels(noWorktree)).not.toContain("Sleep");
  });

  it("builds active local workspace actions", () => {
    const noop = vi.fn();
    const items = buildWorkspaceContextMenuItems(
      {
        status: "Active",
        worktreePath: "/tmp/workspace",
        remote: false,
      },
      labels,
      {
        rename: noop,
        markAsUnread: noop,
        openInFileManager: noop,
        openInTerminal: noop,
        copyWorkingDirectory: noop,
        copyClaudeSessionId: noop,
        archive: noop,
      },
    );

    expect(itemLabels(items)).toEqual([
      "Rename workspace…",
      "Mark as unread",
      "Open in file manager",
      "Open in terminal",
      "Copy working directory",
      "Copy Claude session ID",
      "Archive",
    ]);
  });

  it("ends an active workspace's menu with a red Delete… below Archive", () => {
    const noop = vi.fn();
    const del = vi.fn();
    const items = buildWorkspaceContextMenuItems(
      { status: "Active", worktreePath: "/tmp/workspace", remote: false },
      labels,
      { markAsUnread: noop, archive: noop, delete: del },
    );
    const tail = items.slice(-3);
    expect(tail[0]).toMatchObject({ label: "Archive" });
    expect(tail[0]).not.toHaveProperty("variant", "danger");
    expect(tail[1]).toEqual({ type: "separator" });
    expect(tail[2]).toMatchObject({ label: "Delete…", variant: "danger" });
    (tail[2] as ActionItem).onSelect();
    expect(del).toHaveBeenCalledOnce();
  });

  it("names the branch cost on Archive when archiving deletes the branch", () => {
    const noop = vi.fn();
    const items = buildWorkspaceContextMenuItems(
      { status: "Active", worktreePath: "/tmp/workspace", remote: false, archiveDeletesBranch: true },
      labels,
      { markAsUnread: noop, archive: noop },
    );
    expect(itemLabels(items)).not.toContain("Archive");
    // It can't be undone in this mode, so it is red like Delete.
    expect(items.find((i) => "label" in i && i.label === "Archive and delete branch")).toMatchObject({
      variant: "danger",
    });
  });

  it("builds archived local workspace actions and disables missing worktree actions", () => {
    const noop = vi.fn();
    const items = actionable(
      buildWorkspaceContextMenuItems(
        {
          status: "Archived",
          worktreePath: null,
          remote: false,
        },
        labels,
        {
          rename: noop,
          markAsUnread: noop,
          restore: noop,
          delete: noop,
        },
      ),
    );

    expect(items.map((item) => item.label)).toEqual([
      "Rename workspace…",
      "Mark as unread",
      "Open in file manager",
      "Open in terminal",
      "Copy working directory",
      "Copy Claude session ID",
      "Restore",
      "Delete",
    ]);
    expect(items.find((item) => item.label === "Open in file manager")?.disabled).toBe(true);
    expect(items.find((item) => item.label === "Open in terminal")?.disabled).toBe(true);
    expect(items.find((item) => item.label === "Copy working directory")?.disabled).toBe(true);
    expect(items.find((item) => item.label === "Copy Claude session ID")?.disabled).toBe(true);
    expect(items.find((item) => item.label === "Delete")?.variant).toBe("danger");
  });

  it("keeps remote workspace actions intentionally small", () => {
    const noop = vi.fn();
    const items = buildWorkspaceContextMenuItems(
      {
        status: "Active",
        worktreePath: "/remote/workspace",
        remote: true,
      },
      labels,
      {
        markAsUnread: noop,
        archive: noop,
      },
    );

    expect(itemLabels(items)).toEqual(["Mark as unread", "Archive"]);
  });

  it("adds a Wakes at line to Sleep and a Next run item that opens the task", () => {
    const noop = vi.fn();
    const openNextRun = vi.fn();
    const nextRun = {
      taskId: "t1",
      taskTitle: "Triage new issues",
      wakesWhen: "09:00",
      nextWhen: "Today 09:00",
    };
    const items = actionable(
      buildWorkspaceContextMenuItems(
        { status: "Active", worktreePath: "/tmp/workspace", remote: false, nextRun },
        labels,
        { markAsUnread: noop, sleep: noop, wake: noop, openNextRun },
      ),
    );
    const sleep = items.find((item) => item.label === "Sleep");
    expect(sleep?.description).toBe("Wakes at 09:00 for Triage new issues");
    const next = items.find((item) => item.label === "Next run · Today 09:00");
    expect(itemLabels(items).indexOf("Next run · Today 09:00")).toBe(
      itemLabels(items).indexOf("Sleep") + 1,
    );
    next?.onSelect();
    expect(openNextRun).toHaveBeenCalledOnce();
  });

  it("adds nothing without a schedule", () => {
    const noop = vi.fn();
    const items = actionable(
      buildWorkspaceContextMenuItems(
        { status: "Active", worktreePath: "/tmp/workspace", remote: false, nextRun: null },
        labels,
        { markAsUnread: noop, sleep: noop, wake: noop, openNextRun: noop },
      ),
    );
    expect(items.find((item) => item.label === "Sleep")?.description).toBeUndefined();
    expect(itemLabels(items).some((l) => l.startsWith("Next run"))).toBe(false);
  });
});
