// @vitest-environment happy-dom
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { BotList } from "../../types/bots";
import type { WorkflowRunDetail } from "../../types/workflowRuns";
import { bot, CHAT, listed, run, runAgent, session, workspace, WS } from "../chat/bots/fixtures";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { BotTaskForm } from "./BotTaskForm";

const { invoke } = vi.hoisted(() => ({
  invoke: vi.fn<(command: string, args?: Record<string, unknown>) => Promise<unknown>>(),
}));

vi.mock("@tauri-apps/api/core", async (original) => ({ ...await original<object>(), invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

const start = vi.fn<() => Promise<{ run_id: string }>>();
const bots = vi.fn<(id: string) => Promise<BotList>>();
const onStarted = vi.fn();
const onBusyChange = vi.fn();

beforeEach(() => {
  useAppStore.setState({
    repositories: [],
    workspaces: [workspace()],
    selectedWorkspaceId: null,
    sessionsByWorkspace: {},
    sessionsLoadedByWorkspace: {},
    selectedSessionIdByWorkspaceId: {},
    workflowRuns: {},
  });
  onStarted.mockClear();
  onBusyChange.mockClear();
  start.mockReset().mockResolvedValue({ run_id: "new-run" });
  bots.mockReset().mockResolvedValue({
    workspace_trust: "untrusted",
    repository_problem: null,
    bots: [
      listed("reviewer", "Reviewer"),
      listed("untrusted", "Untrusted", { source: "repository" }),
      listed("unavailable", "Unavailable", { unavailable: "approval_left" }),
      listed("broken", "Broken", { issues: [{ issue: "no_instructions" }] }),
      listed("shadowed", "Shadowed", { shadowed_by: "app" }),
      listed("unapproved", "Unapproved", { access: null }),
    ],
  });
  let created = false;
  invoke.mockReset().mockImplementation(async (command, args) => {
    switch (command) {
      case "list_bots": return bots(String(args?.workspaceId));
      case "list_chat_sessions": return [
        session(CHAT), session("tab-reviewer"), session("old", { status: "Archived" }),
        session("other-chat", { workspace_id: "other" }),
        ...(created ? [session("new-chat")] : []),
      ];
      case "list_workflow_runs": return [run()];
      case "create_chat_session":
        created = true;
        return session("new-chat");
      case "start_bot_run": return start();
      case "get_workflow_run": return run({ id: "new-run" });
      default: return [];
    }
  });
});

afterEach(cleanupUi);

async function form(source: WorkflowRunDetail | null = null) {
  const { container } = await renderUi(
    <BotTaskForm source={source} initialRepositoryId="repo-1" initialHandle="reviewer"
      onCancel={vi.fn()} onStarted={onStarted} onBusyChange={onBusyChange} />,
  );
  return container;
}

function enter(el: HTMLTextAreaElement, value: string) {
  return actUi(() => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

const submit = (el: HTMLElement) => el.querySelector<HTMLButtonElement>('button[type="submit"]')!;

describe("BotTaskForm", () => {
  it("limits targets to a local worktree, active human chats and runnable bots", async () => {
    useAppStore.setState({ workspaces: [
      workspace(), workspace({ id: "other", remote_connection_id: "remote" }),
      workspace({ id: "missing", worktree_path: null }), workspace({ id: "archived", status: "Archived" }),
    ] });
    const el = await form();
    expect(Array.from(el.querySelectorAll("select"), (s) => Array.from(s.options, (o) => o.value)))
      .toEqual([["", WS], ["", CHAT], ["", "reviewer"]]);
    expect(invoke).toHaveBeenCalledWith("list_bots", { repositoryId: "repo-1", workspaceId: WS });
    expect(submit(el).disabled).toBe(true);
    await enter(el.querySelector("textarea")!, "   ");
    expect(submit(el).disabled).toBe(true);
    await enter(el.querySelector("textarea")!, "  Look here  ");
    expect(start).not.toHaveBeenCalled();
    await actUi(() => submit(el).click());
    expect(invoke).toHaveBeenCalledWith("start_bot_run", { input: {
      workspace_id: WS, chat_session_id: CHAT, chat_message_id: null,
      handles: ["reviewer"], message: "Look here", quote: null,
    } });
    expect(invoke.mock.calls.map(([name]) => name)).toEqual([
      "list_bots", "list_chat_sessions", "list_workflow_runs", "start_bot_run", "get_workflow_run",
    ]);
    expect(onStarted).toHaveBeenCalledWith(WS, "new-run");
  });

  it("shows the access granted to the selected bot, even if it asked for more", async () => {
    bots.mockResolvedValue({
      workspace_trust: "trusted", repository_problem: null,
      bots: [listed("reviewer", "Reviewer", {
        source: "repository", bot: { ...bot("reviewer", "Reviewer"), permission: "full" },
        approval: "approved", access: "review",
      })],
    });
    const el = await form();
    expect(el.textContent).toContain("Read-only review");
    expect(el.textContent).not.toContain("Full access");
  });

  it("keeps the source workspace fixed and only sends the reviewed context on explicit submission", async () => {
    const el = await form(run({
      agents: [runAgent("reviewer", { status: "finished", report: { text: "Prior answer" } })],
    }));
    expect(el.querySelector("select")!.disabled).toBe(true);
    expect(el.querySelectorAll("textarea")).toHaveLength(1);
    await actUi(() => el.querySelector<HTMLButtonElement>('[role="switch"]')!.click());
    const [quote, instructions] = el.querySelectorAll("textarea");
    expect(quote.value).toContain("Is this safe?");
    expect(quote.value).toContain("Prior answer");
    await enter(quote, "Edited context");
    await enter(instructions, "Inspect it again");
    expect(start).not.toHaveBeenCalled();
    await actUi(() => submit(el).click());
    expect(invoke).toHaveBeenCalledWith("start_bot_run", { input: {
      workspace_id: WS, chat_session_id: CHAT, chat_message_id: null,
      handles: ["reviewer"], message: "Inspect it again", quote: "Edited context",
    } });
  });

  it("creates a chat only on request and never duplicates it or the launch on retry", async () => {
    start.mockRejectedValueOnce({ code: "busy", message: "Please retry" });
    const el = await form(run());
    await actUi(() => Array.from(el.querySelectorAll("button")).find((b) => b.textContent === "New chat")!.click());
    expect(start).not.toHaveBeenCalled();
    expect(useAppStore.getState().sessionsByWorkspace[WS].map((s) => s.id)).toEqual([CHAT, "tab-reviewer", "new-chat"]);
    await enter(el.querySelector("textarea")!, "Try again");
    await actUi(() => {
      for (let i = 0; i < 2; i++) {
        el.querySelector("form")!.dispatchEvent(new Event("submit", { cancelable: true, bubbles: true }));
      }
    });
    expect(start).toHaveBeenCalledTimes(1);
    expect(onStarted).not.toHaveBeenCalled();
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Please retry");
    expect(el.querySelector("textarea")!.value).toBe("Try again");
    expect(invoke).toHaveBeenCalledWith("start_bot_run", { input: expect.objectContaining({
      chat_session_id: "new-chat", message: "Try again", quote: null,
    }) });
    await actUi(() => submit(el).click());
    expect(start).toHaveBeenCalledTimes(2);
    expect(invoke.mock.calls.filter(([cmd]) => cmd === "create_chat_session")).toHaveLength(1);
    expect(onStarted).toHaveBeenCalledTimes(1);
    expect(onBusyChange.mock.calls.map(([v]) => v)).toEqual([true, false, true, false, true, false]);
  });

  it("keeps the draft while retrying failed target discovery", async () => {
    bots.mockRejectedValueOnce(new Error("Targets failed"));
    const el = await form();
    expect(el.querySelector('[role="alert"]')?.textContent).toContain("Targets failed");
    await enter(el.querySelector("textarea")!, "Inspect");
    expect(submit(el).disabled).toBe(true);
    await actUi(() => el.querySelector<HTMLButtonElement>('[role="alert"] button')!.click());
    expect(submit(el).disabled).toBe(false);
    expect(el.querySelector("textarea")!.value).toBe("Inspect");
    expect(start).not.toHaveBeenCalled();
  });

  it("does not reuse another workspace’s bots after switching targets", async () => {
    useAppStore.setState({ workspaces: [workspace(), workspace({ id: "other", repository_id: "repo-2" })] });
    let resolve!: (list: BotList) => void;
    bots.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    const el = await form();
    const select = el.querySelector("select")!;
    await actUi(() => {
      select.value = "other";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => resolve({
      workspace_trust: "trusted", repository_problem: null, bots: [listed("stale", "Stale")],
    }));
    expect(el.textContent).not.toContain("Stale");
    expect(el.querySelectorAll("select")[1].value).toBe("other-chat");
    expect(el.querySelectorAll("select")[2].textContent).toContain("Reviewer");
    expect(el.querySelectorAll("select")[2].value).toBe("");
  });
});
