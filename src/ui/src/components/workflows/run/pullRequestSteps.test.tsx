// @vitest-environment happy-dom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowRunDetail, WorkflowVisitPullRequest } from "../../../types/workflowRuns";
import { CHAT, session, workspace, WS } from "../../chat/bots/fixtures";
import { WorkspaceTurnNotice } from "../../chat/bots/WorkspaceTurnNotice";
import { atPlanGate, stepStates, visit } from "./fixtures";
import { WorkflowRunCard } from "./WorkflowRunCard";
import { WorkflowRunPage } from "./WorkflowRunPage";

const mocks = vi.hoisted(() => ({ getWorkflowRun: vi.fn(), openUrl: vi.fn(async () => {}) }));

vi.mock("../../../services/tauri", async (original) => ({
  ...(await original<object>()),
  openUrl: mocks.openUrl,
}));
vi.mock("../../../services/tauri/workflowRuns", () => ({
  getWorkflowRun: mocks.getWorkflowRun,
  listWorkflowRuns: vi.fn(async () => []),
  onWorkflowRunUpdated: vi.fn(async () => () => {}),
}));

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let host: HTMLDivElement;

const text = () => host.textContent ?? "";
const prButton = () => host.querySelector<HTMLButtonElement>('[data-field="pull-request"]');
const entry = (n: number) => host.querySelector<HTMLElement>(`[data-testid="run-history"] [data-visit="${n}"]`)!;
const question = () => host.querySelector<HTMLElement>('[data-testid="run-question"]')!;

async function page(detail: WorkflowRunDetail) {
  mocks.getWorkflowRun.mockResolvedValue(detail);
  await act(async () => root.render(<WorkflowRunPage key={Math.random()} runId={detail.id} />));
  await act(async () => {});
}
async function card(detail: WorkflowRunDetail) {
  await act(async () => root.render(<WorkflowRunCard run={detail} workflow={detail.workflow!} />));
}

const shown = (over: Partial<WorkflowVisitPullRequest> = {}): WorkflowVisitPullRequest => ({
  phase: "pushing",
  branch: "feat/x",
  pull_request: null,
  problem: null,
  ...over,
});
const opened = (over = {}) => ({ number: 7, url: "https://example.test/pr/7", commit: "abc", created: true, ...over });

const working = (pr: WorkflowVisitPullRequest) =>
  atPlanGate({
    status: "running",
    question: null,
    current_step: "open_pr",
    asks_before_push: false,
    history: [visit(3, "open_pr", { status: "running", finished_at: null, pull_request: pr })],
  });

/** A run that asks because there is no pull request. */
function asking(code: string, over: Partial<WorkflowVisitPullRequest> = {}, mayBeOpen = false) {
  const problem = { step: "open_pr", why: "action_failed", reason: `no_pull_request: ${code}` };
  const pr = shown({
    phase: "preparing",
    problem: { code: code as never, text: "remote: <b>denied</b>\u202e", may_be_open: mayBeOpen },
    ...over,
  });
  return atPlanGate({
    current_step: "open_pr",
    question: { action_id: "4/open_pr/ask_owner/1", answers: ["retry", "stop"], problem },
    steps: stepStates({ open_pr: { status: "needs_owner" } }),
    history: [
      visit(3, "open_pr", { status: "problem", next: "ask_owner", problem, pull_request: pr }),
      visit(4, "open_pr", { kind: "ask_owner", status: "needs_owner", finished_at: null, problem }),
    ],
  });
}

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

describe("the step that opens a pull request", () => {
  it.each<[WorkflowVisitPullRequest["phase"], string]>([
    ["preparing", "Getting ready to push"],
    ["pushing", "Pushing to feat/x"],
    ["pushed", "Pushed. Looking for a pull request"],
    ["creating", "Opening the pull request"],
  ])("says it is %s, on the page and the card", async (phase, words) => {
    await page(working(shown({ phase })));
    expect(entry(3).textContent).toContain(words);
    const status = host.querySelector('[data-phase] [role="status"]')!.textContent;
    expect(status).toContain(words);
    expect(status).not.toContain("without asking");
    await card(working(shown({ phase })));
    expect(text()).toContain(words);
  });

  it.each<[string, Partial<WorkflowVisitPullRequest>, boolean, string]>([
    ["protected_branch", {}, false, "Nothing was pushed."],
    ["push_failed", { phase: "pushing" }, false, "may have been pushed"],
    ["provider_failed", { phase: "pushed" }, false, "The commit was pushed."],
    ["may_be_open", { phase: "creating" }, true, "look at your repository’s website"],
    ["at_other_commit", {}, true, "The commit was pushed."],
    ["remote_moved", {}, false, "The commit was pushed."],
    ["provider_refused", { phase: "creating" }, false, "refused to open the pull request"],
  ])("says for %s what happened and what was pushed", async (code, over, mayBeOpen, words) => {
    await page(asking(code, over, mayBeOpen));
    expect(question().textContent).toContain(words);
    expect(question().textContent).toContain("“Try again” tries again");
    expect(question().textContent).toContain("What was pushed stays.");
    await card(asking(code, over, mayBeOpen));
    expect(text()).toContain(words);
  });

  it("says to trust the workspace before trying again", async () => {
    await page(asking("workspace_not_trusted"));
    expect(question().textContent).toContain("Trust the workspace first.");
  });

  it("tells the owner to look at the provider only when one may be open", async () => {
    await page(asking("provider_failed", { phase: "pushed" }, true));
    expect(question().textContent).toContain("look at your repository’s website");
    await page(asking("provider_failed", { phase: "pushed" }));
    expect(question().textContent).not.toContain("look at your repository’s website");
  });

  it.each(["running", "stopped"] as const)("says of a %s try that a pull request may be open", async (status) => {
    const problem = { code: "may_be_open" as never, text: "", may_be_open: true };
    const detail = working(shown({ phase: "creating", problem }));
    detail.history = [visit(3, "open_pr", { status, pull_request: shown({ phase: "creating", problem }) })];
    if (status === "running") detail.waiting_for = "bot:";
    await page(detail);
    expect(entry(3).textContent).toContain("A pull request may be open that Claudette could not see.");
  });

  it("shows what git said apart, as text", async () => {
    await page(asking("push_failed"));
    const said = question().querySelector("pre")!;
    expect(said.textContent).toBe("remote: <b>denied</b>⟨U+202E⟩");
    expect(said.querySelector("b")).toBeNull();
    expect(entry(3).querySelector("pre")!.textContent).toContain("denied");
  });

  it("does not say nothing was pushed when an earlier try had pushed", async () => {
    const detail = asking("remote_unreachable");
    detail.history.unshift(visit(1, "open_pr", { status: "problem", pull_request: shown({ phase: "pushed" }) }));
    await page(detail);
    expect(question().textContent).toContain("An earlier one had pushed the commit.");
    expect(question().textContent).not.toContain("Nothing was pushed.");
  });
});

describe("the run's pull request", () => {
  const done = (pr: ReturnType<typeof opened>) =>
    atPlanGate({
      status: "done",
      question: null,
      ended_at: "2026-12-22T11:00:00Z",
      current_step: null,
      pull_request: pr,
      history: [visit(3, "open_pr", { outcome: "created", pull_request: shown({ phase: "created", pull_request: pr }) })],
    });

  it("opens in the browser from the page and the card", async () => {
    await page(done(opened()));
    expect(entry(3).textContent).toContain("Opened pull request #7");
    await act(async () => prButton()!.click());
    await card(done(opened()));
    await act(async () => prButton()!.click());
    expect(mocks.openUrl.mock.calls).toEqual([["https://example.test/pr/7"], ["https://example.test/pr/7"]]);
  });

  it("says when one that was there was used", async () => {
    await page(done(opened({ created: false })));
    expect(entry(3).textContent).toContain("Used pull request #7, which was open already");
  });

  it.each(["javascript:alert(1)", "file:///etc/passwd", "not an address"])("offers no button for %s", async (url) => {
    await card(done(opened({ url })));
    expect(prButton()).toBeNull();
  });
});

describe("sending the work back where no plan was made", () => {
  it("does not speak of a plan on the buttons of the page or the card", async () => {
    const detail = atPlanGate();
    const buttons = () => [...host.querySelectorAll("button")].map((b) => b.textContent);
    for (const render of [page, card]) {
      await render(detail);
      expect(buttons()).toContain("Change the plan");
    }
    const text = structuredClone(detail);
    const changed = text.workflow!.definition.steps as unknown as Record<string, { report?: string }>;
    for (const step of Object.values(changed)) if (step.report === "plan") step.report = "text";
    for (const render of [page, card]) {
      await render(text);
      expect(buttons()).toContain("Ask for changes");
      expect(buttons()).not.toContain("Change the plan");
    }
  });
});

describe("a workflow that is opening a pull request has the workspace", () => {
  const editor = { run_id: "run-1", action_id: "3/open_pr/scm/1", session_id: "", bot: "open_pr", kind: "pull_request" as const };

  it("is what the chat says, and a run that waits for it", async () => {
    useAppStore.setState({ workspaceEditors: { [WS]: editor } });
    await act(async () => root.render(<WorkspaceTurnNotice sessionId={CHAT} />));
    expect(text()).toContain("A workflow is opening a pull request.");
    expect(text()).not.toContain("editing");
    await page(atPlanGate({ status: "running", question: null, current_step: "build", waiting_for: "bot:" }));
    expect(text()).toContain("Starts when the workflow opening a pull request here is done.");
  });
});
