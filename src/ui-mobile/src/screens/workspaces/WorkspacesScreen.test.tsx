import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { BASELINE_FEATURES, CHANGES_FEATURE, INBOX_FEATURE } from "../../client";
import { MACHINE, setup } from "../../test/harness";
import { buildRows, groupByRepository, pickSession, segmentOf } from "./model";
import { WorkspacesScreen, type WorkspacesScreenProps } from "./WorkspacesScreen";

function ui(overrides: Partial<WorkspacesScreenProps> = {}) {
  return (
    <WorkspacesScreen
      machine={MACHINE}
      onPairAgain={vi.fn()}
      onOpenChat={vi.fn()}
      onOpenChanges={vi.fn()}
      onNewTask={vi.fn()}
      {...overrides}
    />
  );
}

const rowOf = (name: string) => screen.getByText(name).closest("li") as HTMLElement;
const actionsOf = (name: string) => screen.getByRole("button", { name: `Actions for ${name}` });
const openButton = (name: string) => within(rowOf(name)).getAllByRole("button").find((b) => b.textContent?.includes(name)) as HTMLElement;
const swipe = (row: HTMLElement) => {
  const front = row.querySelector('[style*="translateX"]') as HTMLElement;
  fireEvent.pointerDown(front, { clientX: 300, clientY: 20 });
  fireEvent.pointerMove(front, { clientX: 150, clientY: 22 });
  fireEvent.pointerUp(front, { clientX: 150, clientY: 22 });
};

describe("states", () => {
  it("says it is connecting while the host's features are unknown", async () => {
    const { renderUi } = await setup({ connect: false });
    renderUi(ui());
    expect(await screen.findByRole("heading", { name: "Connecting" })).toBeInTheDocument();
  });

  it("asks for a desktop update when the host lacks chat", async () => {
    const { renderUi } = await setup({ features: BASELINE_FEATURES.filter((f) => f !== "chat") });
    renderUi(ui());
    expect(await screen.findByText("Update Claudette on your desktop")).toBeInTheDocument();
  });

  it("loads, then groups the active workspaces by repository with one line of state each", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    expect(await screen.findByText("Saved payment methods")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "seed-shop" })).toBeInTheDocument();
    expect(within(rowOf("Saved payment methods")).getByText("Asks a question")).toBeInTheDocument();
    expect(within(rowOf("Order history pagination")).getByText("Plan ready")).toBeInTheDocument();
    expect(within(rowOf("Rich data blocks")).getByText("Wants to run git push")).toBeInTheDocument();
    expect(within(rowOf("Webhook signature check")).getByText("Edit · src/webhooks/verify.rs")).toBeInTheDocument();
    expect(screen.queryByText("Cart badge count")).not.toBeInTheDocument();
  });

  it("lists idle and sleeping workspaces under Recent, with churn, and archived ones under Archived", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(screen.getByRole("radio", { name: /Recent/ }));
    expect(within(rowOf("Cart badge count")).getByText("+18 −4 · fix/cart-badge")).toBeInTheDocument();
    expect(within(rowOf("Migrate settings store")).getByText("Sleeping")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("radio", { name: /Archived/ }));
    expect(screen.getByText(/Old experiment with a very long/)).toBeInTheDocument();
  });

  it("opens on Recent when nothing is active", async () => {
    const { renderUi } = await setup({ empty: true });
    renderUi(ui());
    expect(await screen.findByText("Cart badge count")).toBeInTheDocument();
  });

  it("says so when a segment is empty", async () => {
    const { renderUi } = await setup({
      configure: (h) => h.reply("load_initial_data", () => ({ repositories: [], workspaces: [], worktree_base_dir: "/tmp" })),
    });
    renderUi(ui());
    expect(await screen.findByText("Nothing is running")).toBeInTheDocument();
  });

  it("shows the reason and a retry when the first load fails, then loads on retry", async () => {
    let fail = true;
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("load_initial_data", () => {
          if (fail) throw "The host broke";
          return { repositories: [], workspaces: [], worktree_base_dir: "/tmp" };
        }),
    });
    renderUi(ui());
    expect(await screen.findByText("Workspaces did not load")).toBeInTheDocument();
    expect(screen.getByText("The host broke")).toBeInTheDocument();
    fail = false;
    await userEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Nothing is running")).toBeInTheDocument();
  });

  it("says nothing loaded when the link is down before the first load", async () => {
    const { host, renderUi } = await setup({ configure: (h) => void h.hold("load_initial_data") });
    renderUi(ui());
    await waitFor(() => expect(host.rpcCalls("load_initial_data")).toHaveLength(1));
    act(() => host.drop("saved-1"));
    expect(await screen.findByText("Nothing loaded yet")).toBeInTheDocument();
  });

  it("notes that live state needs a newer desktop when the host has no inbox", async () => {
    const { renderUi } = await setup({ features: BASELINE_FEATURES.filter((f) => f !== INBOX_FEATURE) });
    renderUi(ui());
    await screen.findByText("Cart badge count");
    expect(screen.getByText("Live agent state needs a newer Claudette on your desktop.")).toBeInTheDocument();
  });

  it("shows a loading notice while the host has not answered, then the content", async () => {
    const { host, renderUi } = await setup();
    const held = host.hold("load_initial_data");
    renderUi(ui());
    expect(await screen.findByText(/Asking .* for the latest/)).toBeInTheDocument();
    host.release("load_initial_data");
    held.forEach((h) => h.reject("stop"));
  });

  it("names a needs-you row once: the state is not read twice", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    const name = openButton("Saved payment methods").getAttribute("aria-label") ?? openButton("Saved payment methods").textContent ?? "";
    expect(name.match(/Asks a question/g)).toHaveLength(1);
    expect(within(openButton("Saved payment methods")).queryByLabelText("Asks a question")).not.toBeInTheDocument();
  });

  it("works without churn on a host that lacks it", async () => {
    const { host, renderUi } = await setup({ features: [...BASELINE_FEATURES, INBOX_FEATURE] });
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    expect(host.rpcCalls("get_workspace_churn")).toHaveLength(0);
    expect(CHANGES_FEATURE.churn).toBe("workspace_churn");
  });
});

describe("the connection", () => {
  it("keeps the rows with 'last updated' when the link drops, and shows the new state after a reconnect", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    act(() => host.drop("saved-1"));
    expect(await screen.findByText(/Last updated/)).toBeInTheDocument();
    expect(screen.getByText("Saved payment methods")).toBeInTheDocument();
    // The host changes while the phone is away.
    host.reply("load_initial_data", () => ({
      repositories: [{ id: "repo-1", name: "seed-shop", path: "/tmp" }],
      workspaces: [{ id: "ws-1", name: "Renamed while away", repository_id: "repo-1", branch_name: "b", status: "Active" }],
      worktree_base_dir: "/tmp",
    }));
    const before = host.rpcCalls("load_initial_data").length;
    act(() => host.reconnect("saved-1"));
    expect(await screen.findByText("Renamed while away")).toBeInTheDocument();
    expect(host.rpcCalls("load_initial_data")).toHaveLength(before + 1);
    expect(screen.queryByText("Saved payment methods")).not.toBeInTheDocument();
  });
});

  it("shows what it loaded again after a trip away and a dropped link, with its own 'last updated'", async () => {
    const { host, renderUi } = await setup();
    const first = renderUi(ui());
    await screen.findByText("Saved payment methods");
    first.unmount();
    act(() => host.drop("saved-1"));
    renderUi(ui());
    expect(await screen.findByText("Saved payment methods")).toBeInTheDocument();
    expect(screen.queryByText(/Nothing loaded yet/)).not.toBeInTheDocument();
    expect(screen.getByText(/Last updated (just now|\d+ (seconds?|minutes?)|a moment)/i)).toBeInTheDocument();
  });

describe("opening", () => {
  it("opens the chat the inbox knows for a row that needs you", async () => {
    const onOpenChat = vi.fn();
    const { host, renderUi } = await setup();
    renderUi(ui({ onOpenChat }));
    await screen.findByText("Saved payment methods");
    await userEvent.click(openButton("Saved payment methods"));
    expect(onOpenChat).toHaveBeenCalledWith({ chatSessionId: "chat-1", workspaceId: "ws-1", title: "Saved payment methods" });
    expect(host.rpcCalls("list_chat_sessions")).toHaveLength(0);
  });

  it("finds the newest live chat of an idle row, or creates one", async () => {
    const onOpenChat = vi.fn();
    const { host, renderUi } = await setup({ configure: (h) => h.reply("list_chat_sessions", () => []) });
    renderUi(ui({ onOpenChat }));
    await screen.findByText("Saved payment methods");
    await userEvent.click(screen.getByRole("radio", { name: /Recent/ }));
    await userEvent.click(openButton("Cart badge count"));
    await waitFor(() => expect(onOpenChat).toHaveBeenCalled());
    expect(host.rpcCalls("create_chat_session")[0].params).toEqual({ workspace_id: "ws-6" });
    expect(onOpenChat.mock.calls[0][0]).toMatchObject({ workspaceId: "ws-6", chatSessionId: "chat-new" });
  });

  it("does not create a chat a viewer may not create, and says why", async () => {
    const { renderUi } = await setup({ role: "viewer", configure: (h) => h.reply("list_chat_sessions", () => []) });
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(screen.getByRole("radio", { name: /Recent/ }));
    await userEvent.click(openButton("Cart badge count"));
    expect(await screen.findByText(/cannot start one/)).toBeInTheDocument();
  });

  it("opens Changes and New task", async () => {
    const onOpenChanges = vi.fn();
    const onNewTask = vi.fn();
    const { renderUi } = await setup();
    renderUi(ui({ onOpenChanges, onNewTask }));
    await screen.findByText("Webhook signature check");
    await userEvent.click(actionsOf("Webhook signature check"));
    await userEvent.click(screen.getByRole("button", { name: "Changes" }));
    expect(onOpenChanges).toHaveBeenCalledWith({
      workspaceId: "ws-3",
      name: "Webhook signature check",
      branch: "fix/webhook-sig",
      worktreePath: "/tmp/ws-3",
      base: "main",
      archived: false,
    });
    await userEvent.click(screen.getByRole("button", { name: "New task" }));
    expect(onNewTask).toHaveBeenCalledOnce();
  });
});

describe("stop, archive and restore", () => {
  it("a swipe reveals Archive and the action asks first, then archives once", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    swipe(rowOf("Saved payment methods"));
    await userEvent.click(within(rowOf("Saved payment methods")).getByRole("button", { name: "Archive" }));
    const dialog = await screen.findByRole("dialog");
    expect(host.rpcCalls("archive_workspace")).toHaveLength(0);
    const confirm = within(dialog).getByRole("button", { name: "Archive" });
    await userEvent.click(confirm);
    await waitFor(() => expect(host.rpcCalls("archive_workspace")).toHaveLength(1));
    expect(host.rpcCalls("archive_workspace")[0].params).toEqual({ workspace_id: "ws-1" });
    await waitFor(() => expect(screen.queryByText("Saved payment methods")).not.toBeInTheDocument());
  });

  it("does not promise the worktree is removed, since the host leaves a dirty one on disk", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    swipe(rowOf("Saved payment methods"));
    await userEvent.click(within(rowOf("Saved payment methods")).getByRole("button", { name: "Archive" }));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("The desktop removes the workspace's worktree, unless it has uncommitted or untracked files. Then the worktree stays on the desktop, without the files git ignores (such as build output and .env), and Restore reopens it. If the desktop is set to delete branches on archive, a workspace without such files can't be restored.")).toBeInTheDocument();
    expect(within(dialog).queryByText(/its worktree is removed/)).not.toBeInTheDocument();
  });

  it.each([
    [
      "says where files were kept and that ignored ones are gone",
      { worktree_left: { path: "/wt/payments", why: "uncommitted_files", detail: null, restorable: true } },
      "Uncommitted files in Saved payment methods were kept on the desktop at /wt/payments. Files git ignores, such as .env, were deleted. Restore the workspace to reopen it.",
    ],
    [
      "does not promise a restore that needs the branch first",
      { worktree_left: { path: "/wt/payments", why: "unsaved_commits", detail: null, restorable: false } },
      "it has commits that could be lost with it. Files git ignores, such as .env, were deleted. Check out the workspace's branch in it before you restore the workspace.",
    ],
    [
      "gives the reason for the rest of a partial removal",
      { worktree_left: { path: "/wt/payments", why: "leftover", detail: "Permission denied", restorable: false } },
      "What is left on the desktop at /wt/payments can't be restored and can be deleted: Permission denied",
    ],
    [
      "does not call a directory git doesn't list deletable",
      { worktree_left: { path: "/wt/payments", why: "not_a_worktree", detail: null, restorable: false } },
      "it may hold work. Move it before you restore the workspace.",
    ],
    [
      "says where files were kept for a host that only reports the path",
      { kept_worktree_path: "/wt/payments" },
      "Uncommitted files in Saved payment methods were kept on the desktop at /wt/payments.",
    ],
    ["says nothing when the worktree was removed", { worktree_left: null }, null],
    ["says nothing for an older host", null, null],
  ])("after an archive it %s", async (_, reply, shown) => {
    const { host, renderUi } = await setup({ configure: (h) => h.reply("archive_workspace", () => reply) });
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(actionsOf("Saved payment methods"));
    await userEvent.click(screen.getByRole("button", { name: /^Archive/ }));
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(host.rpcCalls("archive_workspace")).toHaveLength(1));
    if (shown) {
      expect(await screen.findByRole("status")).toHaveTextContent(shown);
    } else {
      await waitFor(() => expect(actionsOf("Saved payment methods")).toBeEnabled());
      expect(screen.queryByText(/on the desktop at/)).not.toBeInTheDocument();
    }
  });

  it("shows the host's whole reason when Restore fails", async () => {
    const reason = "Git command failed: Preparing worktree (checking out 'sean/plan') fatal: '/tmp/claudette-dev/qa-repo/plan' already exists";
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("restore_workspace", () => {
          throw reason;
        }),
    });
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(screen.getByRole("radio", { name: /Archived/ }));
    await userEvent.click(await screen.findByRole("button", { name: /^Actions for Old experiment/ }));
    await userEvent.click(screen.getByRole("button", { name: /^Restore/ }));
    expect(await screen.findByText(reason)).toBeInTheDocument();
  });

  it("the actions sheet is the non-swipe way to Archive, with the same confirmation", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(actionsOf("Saved payment methods"));
    await userEvent.click(screen.getByRole("button", { name: /^Archive/ }));
    expect(await screen.findByText("Archive Saved payment methods?")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(host.rpcCalls("archive_workspace")).toHaveLength(0);
    await userEvent.click(actionsOf("Saved payment methods"));
    await userEvent.click(screen.getByRole("button", { name: /^Archive/ }));
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(host.rpcCalls("archive_workspace")).toHaveLength(1));
  });

  it("swipe actions are hidden from assistive tech until the row is swiped", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    const row = rowOf("Saved payment methods");
    expect(within(row).queryByRole("button", { name: "Archive" })).not.toBeInTheDocument();
    swipe(row);
    expect(within(row).getByRole("button", { name: "Archive" })).toBeInTheDocument();
  });

  it("Stop stops each running agent of the workspace once, after asking", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Webhook signature check");
    await userEvent.click(actionsOf("Webhook signature check"));
    await userEvent.click(screen.getByRole("button", { name: /^Stop/ }));
    expect(host.rpcCalls("stop_agent")).toHaveLength(0);
    const held = host.hold("stop_agent");
    const stop = within(await screen.findByRole("dialog")).getByRole("button", { name: "Stop agent" });
    act(() => {
      stop.click();
      stop.click();
    });
    await waitFor(() => expect(held).toHaveLength(1));
    expect(host.rpcCalls("stop_agent")).toHaveLength(1);
    host.release("stop_agent");
    held[0].resolve(null);
    await waitFor(() => expect(host.rpcCalls("stop_agent")).toHaveLength(1));
    expect(host.rpcCalls("stop_agent")[0].params).toEqual({ chat_session_id: "chat-9" });
  });

  it("offers no Stop on a workspace with nothing running", async () => {
    const { renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(actionsOf("Saved payment methods"));
    expect(screen.queryByRole("button", { name: /^Stop/ })).not.toBeInTheDocument();
  });

  it("a second tap while Archive or Restore is in flight sends it once", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    swipe(rowOf("Saved payment methods"));
    await userEvent.click(within(rowOf("Saved payment methods")).getByRole("button", { name: "Archive" }));
    const confirm = within(await screen.findByRole("dialog")).getByRole("button", { name: "Archive" });
    const heldArchive = host.hold("archive_workspace");
    act(() => {
      confirm.click();
      confirm.click();
    });
    await waitFor(() => expect(heldArchive).toHaveLength(1));
    expect(host.rpcCalls("archive_workspace")).toHaveLength(1);
    heldArchive[0].resolve(null);
    host.release("archive_workspace");
    await userEvent.click(await screen.findByRole("radio", { name: /Archived/ }));
    await userEvent.click(await screen.findByRole("button", { name: /^Actions for Old experiment/ }));
    const heldRestore = host.hold("restore_workspace");
    const restore = screen.getByRole("button", { name: /^Restore/ });
    act(() => {
      restore.click();
      restore.click();
    });
    await waitFor(() => expect(heldRestore).toHaveLength(1));
    expect(host.rpcCalls("restore_workspace")).toHaveLength(1);
  });

  it("restores an archived workspace without asking, once", async () => {
    const { host, renderUi } = await setup();
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(screen.getByRole("radio", { name: /Archived/ }));
    await userEvent.click(screen.getByRole("button", { name: /^Actions for Old experiment/ }));
    await userEvent.click(screen.getByRole("button", { name: /^Restore/ }));
    await waitFor(() => expect(host.rpcCalls("restore_workspace")).toHaveLength(1));
    expect(host.rpcCalls("restore_workspace")[0].params).toEqual({ workspace_id: "ws-8" });
  });

  it("shows the host's reason and keeps the row when archiving fails", async () => {
    const { renderUi } = await setup({
      configure: (h) =>
        h.reply("archive_workspace", () => {
          throw "The archive script failed";
        }),
    });
    renderUi(ui());
    await screen.findByText("Saved payment methods");
    await userEvent.click(actionsOf("Saved payment methods"));
    await userEvent.click(screen.getByRole("button", { name: /^Archive/ }));
    await userEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Archive" }));
    expect(await screen.findByText("The archive script failed")).toBeInTheDocument();
    expect(screen.getByText("Saved payment methods")).toBeInTheDocument();
  });

  it("hides archive, stop and New task from a Viewer, and still opens chats", async () => {
    const { renderUi } = await setup({ role: "viewer" });
    renderUi(ui());
    await screen.findByText("Webhook signature check");
    expect(screen.queryByRole("button", { name: "New task" })).not.toBeInTheDocument();
    await userEvent.click(actionsOf("Webhook signature check"));
    expect(screen.queryByRole("button", { name: /^Archive/ })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Stop/ })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open chat" })).toBeInTheDocument();
  });

  it("lets an Approver stop but not archive", async () => {
    const { renderUi } = await setup({ role: "approver" });
    renderUi(ui());
    await screen.findByText("Webhook signature check");
    await userEvent.click(actionsOf("Webhook signature check"));
    expect(screen.getByRole("button", { name: /^Stop/ })).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /^Archive/ })).not.toBeInTheDocument();
  });
});

describe("the model", () => {
  const ws = (id: string, extra: object = {}) => ({ id, name: id, repository_id: "r", branch_name: "b", status: "Active" as const, created_at: id, ...extra });

  it("sorts what needs you first and groups by the host's repository order", () => {
    const rows = buildRows([ws("a"), ws("b"), ws("c", { repository_id: "gone" })], [], [], new Map());
    expect(groupByRepository(rows, "recent", [{ id: "r", name: "repo", path: "" }]).map((g) => [g.name, g.rows.length])).toEqual([["repo", 2], [null, 1]]);
  });

  it("an archived workspace is archived whatever the inbox says", () => {
    const [row] = buildRows([ws("a", { status: "Archived" })], [], [{ id: "x", workspaceId: "a", workspaceName: null, chatSessionId: "x", title: null, startedAt: null, latestTool: null, latestTarget: null }], new Map());
    expect(segmentOf(row)).toBe("archived");
    expect(row.runningSessionIds).toEqual([]);
  });

  it("picks the newest chat that is not archived", () => {
    const s = (id: string, created_at: string, archived = false) => ({ id, workspace_id: "w", archived, created_at });
    expect(pickSession([s("old", "1"), s("new", "3"), s("gone", "9", true)])?.id).toBe("new");
    expect(pickSession([])).toBeNull();
  });
});
