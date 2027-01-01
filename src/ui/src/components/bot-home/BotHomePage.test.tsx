// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Repository } from "../../types";
import { CHAT, listed, run, runAgent, session, workspace, WS } from "../chat/bots/fixtures";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { BotHomePage } from "./BotHomePage";
import { botTasks } from "./botHomeModel";
import { sessionIds } from "./BotSpend";
import { finishTrend, matches } from "./taskFilters";

const { invoke } = vi.hoisted(() => ({
  invoke: vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({ ...await original<object>(), invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

function repository(id: string, name: string): Repository {
  return {
    id, name, path: "/" + name, path_slug: name, icon: null, created_at: "", sort_order: 0,
    setup_script: null, custom_instructions: null, branch_rename_preferences: null,
    setup_script_auto_run: false, archive_script: null, archive_script_auto_run: false,
    base_branch: null, default_remote: null, required_inputs: null, path_valid: true, remote_connection_id: null,
  };
}

function button(text: string, root: ParentNode = document) {
  const result = Array.from(root.querySelectorAll("button")).find((el) => el.textContent?.startsWith(text));
  if (!result) throw new Error("Missing control " + text);
  return result;
}

function request(title: string) {
  return document.querySelector<HTMLButtonElement>(`[title="${title}"]`)?.closest("button");
}

beforeEach(() => {
  const now = new Date().toISOString();
  const first = run({ message: "Check billing", created_at: now, agents: [runAgent("Reviewer", { chat_session_id: "tab-reviewer" }), runAgent("docs")] });
  const second = run({
    id: "old", workspace_id: "other", message: "Plan shipping", quote: "Reviewed context",
    created_at: now, ended_at: now, status: "done",
    agents: [runAgent("planner", { status: "finished", report: { text: "Ready to ship" } })],
  });
  useAppStore.setState({
    botHomeOpen: true,
    selectedWorkspaceId: WS,
    repositories: [repository("repo-1", "Claudette"), repository("repo-2", "Relay")],
    workspaces: [workspace(), workspace({ id: "other", repository_id: "repo-2", branch_name: "fix/orders" })],
    workflowRuns: { [WS]: [first], other: [second] },
    workflowRunsFailed: {},
    sessionsByWorkspace: { [WS]: [session("tab-reviewer", { needs_attention: true })] },
    sessionsLoadedByWorkspace: { [WS]: true },
    selectedSessionIdByWorkspaceId: {},
  });
  invoke.mockReset().mockImplementation(async (cmd, args) => {
    switch (cmd) {
      case "list_bots": return { bots: [listed("reviewer", "Reviewer")], repository_problem: null };
      case "list_chat_sessions": return [session(CHAT, { workspace_id: "other" }), session("tab-planner", { workspace_id: "other" })];
      case "get_session_cost": return args?.chatSessionId === "tab-reviewer"
        ? { costUsd: 1.25, unpricedTurns: 0, hasEstimated: true } : { costUsd: null };
      default: return [];
    }
  });
});
afterEach(cleanupUi);

describe("Bot home", () => {
  it("counts a panel once, intersects project and bot scopes and follows live attention", async () => {
    const { container } = await renderUi(<BotHomePage />);
    expect(button("Needs you").textContent).toContain("1");
    expect(container.textContent).toContain("≈$1.25");
    expect(container.textContent).toContain("Partial");
    await actUi(() => button("Reviewer").click());
    expect(request("Plan shipping")).toBeFalsy();
    expect(request("Check billing")).toBeTruthy();
    await actUi(() => button("Relay").click());
    expect(container.textContent).toContain("No tasks match");
    await actUi(() => button("All projects").click());
    await actUi(() => useAppStore.getState().updateChatSession("tab-reviewer", { needs_attention: false }));
    expect(button("Working now").textContent).toContain("1");
    expect(useAppStore.getState().selectedWorkspaceId).toBe(WS);
  });

  it("drills into finished tasks, shows results and opens the session in its own workspace", async () => {
    await renderUi(<BotHomePage />);
    await actUi(() => button("Finished today").click());
    expect(request("Check billing")).toBeFalsy();
    await actUi(() => request("Plan shipping")!.click());
    const dialog = document.querySelector("dialog")!;
    expect(dialog.textContent).toContain("Reviewed context");
    expect(dialog.textContent).toContain("Ready to ship");
    expect(dialog.textContent).not.toContain("Send to chat");
    await actUi(() => button("Open session", dialog).click());
    const state = useAppStore.getState();
    expect(state.botHomeOpen).toBe(false);
    expect(state.selectedWorkspaceId).toBe("other");
    expect(state.selectedSessionIdByWorkspaceId.other).toBe("tab-planner");
  });

  it("allows a follow-up to be cancelled without sending or losing the original detail", async () => {
    await renderUi(<BotHomePage />);
    await actUi(() => request("Plan shipping")!.click());
    await actUi(() => button("Assign follow-up").click());
    expect(document.querySelector("dialog form")).toBeTruthy();
    await actUi(() => button("Cancel").click());
    expect(document.querySelector("dialog")?.textContent).toContain("Ready to ship");
    expect(invoke.mock.calls.some(([cmd]) => cmd === "start_bot_run")).toBe(false);
  });

  it("attributes finishes and unique bot sessions on opposite sides of midnight", () => {
    const now = new Date(2026, 11, 28, 0, 10).getTime();
    const midnight = new Date(now).setHours(0, 0, 0, 0);
    const tasks = botTasks(useAppStore.getState());
    const task = tasks[0];
    task.run = run({
      created_at: new Date(midnight - 1).toISOString(),
      ended_at: new Date(midnight).toISOString(),
      agents: [runAgent("a"), runAgent("a"), runAgent("b", { chat_session_id: CHAT })],
    });
    expect(matches(task, "today", midnight)).toBe(true);
    expect(finishTrend([task], now).at(-1)).toBe(1);
    expect(sessionIds([task], midnight)).toEqual([]);
    expect(sessionIds([task], midnight - 1)).toEqual(["tab-a"]);
  });
});
