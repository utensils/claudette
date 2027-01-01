// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail, WorkflowVisitCommand } from "../../../types/workflowRuns";
import { CHAT, run, session, workspace, WS } from "../../chat/bots/fixtures";
import { WorkspaceTurnNotice } from "../../chat/bots/WorkspaceTurnNotice";
import { atPlanGate, command, DEFINITION, stepStates, visit } from "./fixtures";
import { WorkflowRunCard } from "./WorkflowRunCard";
import { WorkflowRunPage } from "./WorkflowRunPage";

const mocks = vi.hoisted(() => ({
  getWorkflowRun: vi.fn(),
  getWorkflowCommandOutput: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowRuns", () => ({
  ...mocks,
  listWorkflowRuns: vi.fn(async () => []),
  onWorkflowRunUpdated: vi.fn(async () => () => {}),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;

const text = () => host.textContent ?? "";
const button = (name: string) => [...host.querySelectorAll("button")].find((b) => b.textContent === name);
const click = async (name: string) => {
  expect(button(name), name).toBeDefined();
  await act(async () => button(name)!.click());
};
const history = () => host.querySelector<HTMLElement>('[data-testid="run-history"]')!;
const entry = (n: number) => history().querySelector<HTMLElement>(`[data-visit="${n}"]`)!;
const question = () => host.querySelector<HTMLElement>('[data-testid="run-question"]')!;

async function page(detail: WorkflowRunDetail) {
  mocks.getWorkflowRun.mockResolvedValue(detail);
  await act(async () => root.render(<WorkflowRunPage runId={detail.id} />));
  await act(async () => {});
}
async function card(detail: WorkflowRunDetail) {
  await act(async () => root.render(<WorkflowRunCard run={detail} workflow={detail.workflow!} />));
}

/** A run that asks because the checks gave no result. */
function asking(reason: string, result: WorkflowVisitCommand | null): WorkflowRunDetail {
  const problem = { step: "checks", why: "action_failed", reason };
  return atPlanGate({
    current_step: "checks",
    question: { action_id: "4/checks/ask_owner/1", answers: ["retry", "stop"], problem },
    steps: stepStates({ checks: { status: "needs_owner" } }),
    history: [
      visit(3, "checks", { status: "problem", next: "ask_owner", problem, command: result }),
      visit(4, "checks", { kind: "ask_owner", status: "needs_owner", finished_at: null, problem }),
    ],
  });
}

const noResult = (
  reason: Extract<WorkflowVisitCommand["outcome"], { type: "no_result" }>["reason"],
  over: Partial<WorkflowVisitCommand> = {},
) => command({ outcome: { type: "no_result", reason }, ...over });

beforeEach(() => {
  vi.clearAllMocks();
  useAppStore.setState({
    workspaces: [workspace()],
    sessionsByWorkspace: { [WS]: [session(CHAT)] },
    workspaceEditors: {},
    workflowRuns: {},
    workflowComments: {},
    workflowsRunDrafts: {},
    agentQuestions: {},
    planApprovals: {},
    agentApprovals: {},
  });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

describe("a command on the run's page", () => {
  it.each<[string, WorkflowVisitCommand | null, string]>([
    ["passed", command({ outcome: { type: "passed" } }), "Passed"],
    ["failed", command(), "Failed with exit code 2"],
    ["timed out", noResult({ code: "timed_out", after_seconds: 1800 }), "took longer than 30m"],
  ])("says that it %s, and how long it took", async (_name, result, words) => {
    await page(atPlanGate({ status: "running", question: null, current_step: "fix", history: [visit(3, "checks", { command: result })] }));
    expect(entry(3).textContent).toContain(words);
    expect(entry(3).textContent).toContain("1m");
  });

  it("says that it is still running", async () => {
    await page(
      atPlanGate({
        status: "running",
        question: null,
        current_step: "checks",
        history: [visit(3, "checks", { status: "running", finished_at: null })],
      }),
    );
    expect(entry(3).textContent).toContain("Running the command");
    expect(button("Show output")).toBeUndefined();
  });

  it("shows hidden characters and escape codes as what they are", async () => {
    await page(
      atPlanGate({
        history: [visit(3, "checks", { command: command({ output: { text: "a\u001b[31mb\u202ec", dropped_bytes: 0 } }) })],
      }),
    );
    await click("Show output");
    expect(entry(3).querySelector("pre")!.textContent).toBe("a⟨U+001B⟩[31mb⟨U+202E⟩c");
  });

  it("loads the rest of the output, and says when that fails", async () => {
    const result = command({ output: { text: "end", dropped_bytes: 20 }, more_output: true });
    await page(atPlanGate({ history: [visit(3, "checks", { command: result })] }));
    await click("Show output");
    mocks.getWorkflowCommandOutput.mockRejectedValueOnce({ code: "not_found", message: "gone" });
    await click("Show more of the output");
    expect(entry(3).querySelector('[role="alert"]')!.textContent).toContain("gone");
    mocks.getWorkflowCommandOutput.mockResolvedValue({ text: "start and end", dropped_bytes: 0 });
    await click("Show more of the output");
    expect(mocks.getWorkflowCommandOutput).toHaveBeenLastCalledWith("run-1", "3/checks/run/1");
    const output = entry(3).querySelector("pre")!;
    expect(output.textContent).toBe("start and end");
    expect(document.activeElement).toBe(output);
    expect(button("Show more of the output")).toBeUndefined();
    expect(entry(3).textContent).not.toContain("left out");
  });

  it.each<[string, WorkflowVisitCommand | null, string]>([
    ["no_result: not_trusted", noResult({ code: "not_trusted" }, { duration_ms: 0 }), "not trusted, so the command did not run"],
    ["workspace_not_trusted", noResult({ code: "not_trusted" }), "so the command was stopped"],
    ["no_result: program_not_found", noResult({ code: "program_not_found", program: "make" }), "“make” was not found"],
    ["no_result: could_not_start", noResult({ code: "could_not_start", error: "nix said no" }), "could not be started.nix said no"],
    ["no_result: signal", noResult({ code: "signal", signal: 9 }), "(signal 9)"],
    ["no_result: timed_out", noResult({ code: "timed_out", after_seconds: 60 }), "longer than 1m"],
    ["no_result: stopped", noResult({ code: "stopped" }), "stopped before it finished"],
    ["no_result: unknown", noResult({ code: "unknown", error: "lost" }), "not known how the command ended"],
    ["command_changed", null, "is not the one this run started with"],
    ["interrupted", noResult({ code: "interrupted" }, { duration_ms: 0 }), "Claudette closed while the command was at work. It may"],
    ["interrupted: may_still_run", noResult({ code: "interrupted" }, { still_running: true }), "may still be running"],
    ["still_running: claude (process 7)", null, "a bot from before Claudette restarted may still be working in this workspace.claude (process 7)"],
    ["no_result: from_the_future", null, "does not know (from_the_future)"],
  ])("words %s in the question", async (reason, result, words) => {
    await page(asking(reason, result));
    expect(question().textContent).toContain(words);
    expect(question().textContent).toContain("“Try again”");
    expect(question().textContent).toContain("“Stop” ends the workflow");
  });

  it("names the changed files, and counts the rest", async () => {
    const files = Array.from({ length: 20 }, (_, i) => `src/file${i}.rs`);
    await page(asking("no_result: changed_files", noResult({ code: "changed_files" }, { changed_files: { files, count: 31 } })));
    expect(question().querySelectorAll("li code")).toHaveLength(8);
    expect(question().textContent).toContain("src/file0.rs");
    expect(question().textContent).toContain("And 23 more files");
    expect(question().textContent).toContain("The changes stay in the workspace.");
    // The headline is read out: it stays one sentence.
    expect(host.querySelector('[data-phase] [role="status"]')!.textContent).not.toContain("file0");
    expect(entry(3).textContent).toContain("src/file0.rs");
  });

  it("says what else changed when the reason is another one", async () => {
    const result = noResult(
      { code: "interrupted" },
      { changed_files: { files: ["a.rs"], count: 1 }, changed_branch: { from: "feat/x", to: "main" } },
    );
    await page(asking("interrupted", result));
    for (const part of [question(), entry(3)]) {
      expect(part.textContent).toContain("began on the branch feat/x and ended on main.");
      expect(part.textContent).toContain("Files that git tracks were changed:a.rs");
    }
  });

  it("names both branches", async () => {
    await page(
      asking("no_result: changed_branch", noResult({ code: "changed_branch" }, { changed_branch: { from: "feat/x", to: null } })),
    );
    expect(question().textContent).toContain("began on the branch feat/x and ended on no branch");
  });

  it("keeps the words for any step when bots were interrupted", async () => {
    const problem = { step: "build", why: "action_failed", reason: "interrupted" };
    await page(atPlanGate({ current_step: "build", question: { action_id: "q", answers: ["retry", "stop"], problem } }));
    expect(question().textContent).toContain("while this step was at work");
    expect(question().textContent).not.toContain("command");
  });

  it("does not show an older round's result for one that has none", async () => {
    const detail = asking("command_changed", null);
    detail.history.unshift(visit(1, "checks", { command: command() }));
    await page(detail);
    expect(question().textContent).not.toContain("exit code");
    expect(entry(3).textContent).toContain("No result");
    expect(entry(3).textContent).toContain("is not the one this run started with");
  });
});

describe("a command on the card", () => {
  const working = (history: WorkflowRunDetail["history"], current: string) =>
    atPlanGate({ status: "running", question: null, current_step: current, history });

  it("says that it runs", async () => {
    await card(working([visit(3, "checks", { status: "running", finished_at: null })], "checks"));
    expect(text()).toContain("Running the command of “Run checks”.");
  });

  it("says that it failed while the fix is at work", async () => {
    await card(
      working([visit(3, "checks", { command: command() }), visit(4, "fix", { status: "running", finished_at: null })], "fix"),
    );
    expect(text()).toContain("“Run checks” failed with exit code 2. Working on “Fix the problems”.");
  });

  it("says why it gave no result, and what the answers do", async () => {
    await card(asking("no_result: changed_files", noResult({ code: "changed_files" }, { changed_files: { files: ["a.rs"], count: 1 } })));
    expect(text()).toContain("“Run checks”: The command changed files that git tracks");
    expect(text()).toContain("a.rs");
    expect(text()).toContain("“Try again” runs the command again");
  });
});

describe("a workflow's command has the workspace", () => {
  const editor = { run_id: "run-1", action_id: "3/checks/run/1", session_id: "", bot: "checks", kind: "command" as const };

  it("is what the chat says, and not that a bot edits files", async () => {
    useAppStore.setState({ workspaceEditors: { [WS]: editor } });
    await act(async () => root.render(<WorkspaceTurnNotice sessionId={CHAT} />));
    expect(text()).toContain("A workflow’s command is running.");
    expect(text()).not.toContain("editing");
    const detail = run({ workflow: { source: "app", id: "mine", title: "Ship it", definition: DEFINITION } });
    await act(async () => useAppStore.setState({ workflowRuns: { [WS]: [detail] } }));
    expect(text()).toContain("The workflow’s command “Run checks” is running.");
  });

  it("is what a run that waits for it says", async () => {
    useAppStore.setState({ workspaceEditors: { [WS]: editor } });
    await page(atPlanGate({ status: "running", question: null, current_step: "build", waiting_for: "bot:" }));
    expect(text()).toContain("Starts when the workflow’s command that is running here is done.");
  });
});
