// @vitest-environment happy-dom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { SubagentControlCards } from "./SubagentControlCards";
import { useAppStore } from "../../stores/useAppStore";
import { getPendingSubagentControls, type SubagentControl } from "../../services/tauri/subagentRuns";
import { submitAgentAnswer, submitAgentApproval } from "../../services/tauri";
import { subagentSessionKey } from "../../types/subagent";

vi.mock("../../services/tauri", async (original) => ({ ...await original<typeof import("../../services/tauri")>(), submitAgentAnswer: vi.fn(), submitAgentApproval: vi.fn() }));
vi.mock("../../services/tauri/subagentRuns", () => ({ getPendingSubagentControls: vi.fn() }));

const key = subagentSessionKey("peer", "chat");
const makeControl = (id: string): SubagentControl => ({
  tool_use_id: id, tool_name: "AskUserQuestion",
  input: { subagent_run_id: id, questions: [{ question: `Proceed with ${id}?`, options: [{ label: "Yes" }] }] },
});

describe("child approval cards", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useAppStore.setState({ subagentControls: {}, subagentRuns: {} });
  });

  it("accepts either concurrent request while the parent is idle", async () => {
    const store = useAppStore.getState();
    for (const id of ["alpha", "beta"]) store.updateSubagentControl("peer", "chat", id, makeControl(id));
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(<SubagentControlCards sessionId="chat" connectionId="peer" setError={vi.fn()} />));
    expect(container.textContent).toContain("Proceed with alpha?");
    expect(container.textContent).toContain("Proceed with beta?");
    // The second card can be answered first.
    const second = Array.from(container.querySelectorAll("button")).filter((b) => b.textContent?.includes("Yes"))[1];
    await act(async () => { second.click(); });
    expect(submitAgentAnswer).toHaveBeenCalledWith("chat", "beta", { "Proceed with beta?": "Yes" }, "peer");
    expect(container.textContent).not.toContain("Proceed with beta?");
    expect(container.textContent).toContain("Proceed with alpha?");
    await act(async () => root.unmount());
  });

  it("answers a permission asked as a question with the option's id", async () => {
    const options = [{ label: "Go", optionId: "always", kind: "allow_always" }];
    const control = { ...makeControl("alpha"), input: { acpMethod: "session/request_permission", questions: [{ question: "Go on?", options }] } };
    useAppStore.getState().updateSubagentControl("peer", "chat", "alpha", control);
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(<SubagentControlCards sessionId="chat" connectionId="peer" setError={vi.fn()} />));
    const button = Array.from(container.querySelectorAll("button")).find((b) => b.textContent?.includes("Go"))!;
    await act(async () => { button.click(); });
    expect(submitAgentAnswer).toHaveBeenCalledWith("chat", "alpha", { "Go on?": "Go" }, "peer", "always");
    await act(async () => root.unmount());
  });

  it("merges live arrivals and resolutions over an in-flight snapshot", async () => {
    let resolve!: (rows: SubagentControl[]) => void;
    vi.mocked(getPendingSubagentControls).mockReturnValue(new Promise((done) => { resolve = done; }));
    const store = useAppStore.getState();
    const loading = store.reloadSubagentControls("peer", "chat");
    store.updateSubagentControl("peer", "chat", "closed");
    store.updateSubagentControl("peer", "chat", "opened", makeControl("opened"));
    resolve([makeControl("closed"), makeControl("unchanged")]);
    await loading;
    expect(useAppStore.getState().subagentControls[key].map((entry) => entry.tool_use_id)).toEqual(["unchanged", "opened"]);
  });

  it("labels a subagent card by matching run_id or parent tool_use_id", async () => {
    const store = useAppStore.getState();
    store.mergeSubagentRuns("peer", [
      {
        session_id: "chat",
        harness: "claude",
        run_id: "agent-42",
        linked_session_id: null,
        parent_run_id: null,
        tool_use_id: "toolu_parent_42",
        assignment: "Audit auth middleware",
        status: "needs_approval",
        summary: null,
        report_kind: null,
        report_summary: null,
        updated_at: "2026-12-22T00:00:00Z",
        revision: 1,
      },
    ]);
    store.updateSubagentControl("peer", "chat", "host-card-1", {
      tool_use_id: "host-card-1",
      tool_name: "AskUserQuestion",
      input: {
        subagent_run_id: "toolu_parent_42",
        questions: [{ question: "Allow rotation?", options: [{ label: "Yes" }] }],
      },
    });
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () =>
      root.render(<SubagentControlCards sessionId="chat" connectionId="peer" setError={vi.fn()} />),
    );
    expect(container.textContent).toContain("Audit auth middleware");
    expect(container.textContent).toContain("Allow rotation?");
    await act(async () => root.unmount());
  });

  it("asks about a pull request reviewer's post with the whole command", async () => {
    const command = "gh pr comment https://github.com/o/r/pull/7 --body 'Looks good'";
    useAppStore.getState().updateSubagentControl("peer", "chat", "post", {
      tool_use_id: "post", tool_name: "Bash", input: { subagent_run_id: "worker", command },
    });
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(<SubagentControlCards sessionId="chat" connectionId="peer" setError={vi.fn()} />));
    expect(container.textContent).toContain(command);
    const [approve] = container.querySelectorAll("button");
    await act(async () => { approve.click(); });
    expect(submitAgentApproval).toHaveBeenCalledOnce();
    expect(vi.mocked(submitAgentApproval).mock.calls[0].slice(0, 3)).toEqual(["chat", "post", true]);
    await act(async () => root.unmount());
  });
});
