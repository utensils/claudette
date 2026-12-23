// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const backend = vi.hoisted(() => ({ createReviewWorkspace: vi.fn() }));
vi.mock("../../services/tauri/scm", () => backend);

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { ChatSession } from "../../types/chat";
import type { PullRequest, WorkspaceScmLink } from "../../types/plugin";
import type { ReviewRun, ReviewRunState } from "../../types/reviewState";
import type { Workspace } from "../../types/workspace";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { PullRequestWorkspaceSlot } from "./PullRequestWorkspaceSlot";
import { subagentSessionKey } from "../../types/subagent";

const NOW = new Date("2026-12-22T12:00:00Z");
const HEAD = "b".repeat(40);
const OLD = "a".repeat(40);

const pr = (number: number, over: Partial<PullRequest> = {}): PullRequest => ({
  number,
  title: `PR ${number}`,
  url: "",
  state: "open",
  author: "octocat",
  branch: `feat/${number}`,
  base: "main",
  draft: false,
  ci_status: null,
  is_fork: false,
  head_sha: HEAD,
  ...over,
});

const workspace = (id: string, over: Partial<Workspace> = {}) =>
  ({
    id,
    repository_id: "repo-1",
    name: id,
    branch_name: id,
    status: "Active",
    agent_status: "Idle",
    sleeping: false,
    remote_connection_id: null,
    ...over,
  }) as Workspace;

const link = (id: string, over: Partial<WorkspaceScmLink> = {}): WorkspaceScmLink => ({
  workspace_id: id,
  repo_id: "repo-1",
  kind: "pr",
  number: 1,
  url: "",
  title: "",
  created_at: "2026-12-20 10:00:00",
  purpose: "review",
  ...over,
});

const run = (state: ReviewRunState, over: Partial<ReviewRun> = {}): ReviewRun => ({
  chat_session_id: "s1",
  state,
  head_sha: HEAD,
  started_at: "2026-12-22T11:56:00Z",
  ended_at: null,
  ...over,
});

const session = (over: Partial<ChatSession>) =>
  ({ id: "s1", workspace_id: "review-1", needs_attention: false, ...over }) as ChatSession;

function seed(over: Partial<WorkspaceScmLink>, ws: Partial<Workspace> = {}) {
  useAppStore.setState({
    workspaces: [workspace("review-1", ws)],
    workspaceScmLinks: { "review-1": link("review-1", over) },
  });
}

const selectWorkspace = vi.fn();
const selectSession = vi.fn();

beforeEach(() => {
  vi.useFakeTimers({ now: NOW, toFake: ["Date", "setInterval", "clearInterval"] });
  backend.createReviewWorkspace.mockReset();
  selectWorkspace.mockReset();
  selectSession.mockReset();
  useAppStore.setState({
    workspaces: [],
    workspaceScmLinks: {},
    sessionsByWorkspace: {},
    agentApprovals: {},
    agentQuestions: {},
    subagentControls: {},
    reviewLaunches: {},
    reviewSetupSkipped: {},
    settingsOpen: false,
    selectedWorkspaceId: null,
    selectWorkspace,
    selectSession,
  });
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
});

const slot = (p: PullRequest, currentUser = "me", changes: unknown[] = []) => (
  <PullRequestWorkspaceSlot
    repoId="repo-1"
    pr={p}
    currentUser={currentUser}
    changes={changes as never}
  />
);
const render = async (p = pr(1), changes: unknown[] = []) =>
  (await renderUi(slot(p, "me", changes))).container;

const buttons = (ui: HTMLElement) => [...ui.querySelectorAll("button")];
const main = (ui: HTMLElement) =>
  buttons(ui).find((b) => /\(#\d+\)$/.test(b.getAttribute("aria-label") ?? ""));
const openLink = (ui: HTMLElement) =>
  buttons(ui).find((b) => /^(Open|Go to) workspace/.test(b.getAttribute("aria-label") ?? ""));
const glyph = (ui: HTMLElement) => ui.querySelector("[data-state]")?.getAttribute("data-state");
const click = (el: HTMLElement, detail = 1) =>
  actUi(() => void el.dispatchEvent(new MouseEvent("click", { bubbles: true, detail })));

function deferred() {
  const calls: { resolve: (r: unknown) => void; reject: (e: unknown) => void }[] = [];
  backend.createReviewWorkspace.mockImplementation(
    () => new Promise((resolve, reject) => calls.push({ resolve, reject })),
  );
  return calls;
}

const result = (number: number) => ({
  outcome: "created",
  workspace: workspace(`review-${number}`),
  link: link(`review-${number}`, { number, review_run: run("running") }),
  setup_skipped: false,
});

describe("the states", () => {
  it("1: offers a review and its options when there is none", async () => {
    const ui = await render();
    expect(main(ui)!.textContent).toBe("Review");
    expect(ui.querySelector('[aria-label="Review options for #1"]')).not.toBeNull();
    expect(openLink(ui)).toBeUndefined();
  });

  it("2: links the running review with its time, and offers no button", async () => {
    seed({ review_run: run("running") });
    const ui = await render();
    expect(openLink(ui)!.getAttribute("aria-label")).toBe(
      "Open workspace review-1: Reviewing · 4m",
    );
    expect(glyph(ui)).toBe("running");
    expect(main(ui)).toBeUndefined();
    await actUi(() => vi.advanceTimersByTime(60_000));
    expect(ui.textContent).toContain("Reviewing · 5m");
  });

  it("stops the clock while the page is hidden", async () => {
    seed({ review_run: run("running") });
    const ui = await render();
    const visibility = vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
    await actUi(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(vi.getTimerCount()).toBe(0);
    await actUi(() => vi.advanceTimersByTime(120_000));
    expect(ui.textContent).toContain("Reviewing · 4m");
    visibility.mockReturnValue("visible");
    await actUi(() => void document.dispatchEvent(new Event("visibilitychange")));
    expect(ui.textContent).toContain("Reviewing · 6m");
    visibility.mockRestore();
  });

  it.each([
    [{ attention_kind: "Ask" as const }, {}, "Waiting for you", "needs-you"],
    [{ attention_kind: "Ask" as const }, { questions: { s1: {} } }, "Has a question for you", "needs-you"],
    [{ attention_kind: "Plan" as const }, {}, "Has a plan for you to approve", "plan"],
    [{ attention_kind: "Ask" as const }, { approvals: { s1: {} } }, "Waiting for your approval", "needs-you"],
  ])("3: says what waits (%#) and opens it there", async (attention, waiting, text, state) => {
    seed({ review_run: run("running") });
    useAppStore.setState({
      sessionsByWorkspace: { "review-1": [session({ needs_attention: true, ...attention })] },
      agentApprovals: ((waiting as { approvals?: object }).approvals ?? {}) as never,
      agentQuestions: ((waiting as { questions?: object }).questions ?? {}) as never,
    });
    const ui = await render();
    expect(ui.textContent).toContain(text);
    expect(glyph(ui)).toBe(state);
    expect(main(ui)).toBeUndefined();
    await click(openLink(ui)!);
    expect(selectWorkspace).toHaveBeenCalledWith("review-1");
    expect(selectSession).toHaveBeenCalledWith("review-1", "s1");
  });

  it("3: a turn that ended on a question waits for you", async () => {
    seed({ review_run: run("waiting") });
    expect((await render()).textContent).toContain("Waiting for you");
  });

  it.each([
    ["stopped" as const, "Review was stopped"],
    ["failed" as const, "Review didn't finish"],
  ])("says a review ended %s and offers another", async (state, text) => {
    seed({ review_run: run(state), reviewed_sha: OLD });
    const ui = await render();
    expect(ui.textContent).toContain(text);
    expect(openLink(ui)).toBeDefined();
    expect(main(ui)!.textContent).toBe("Review again");
  });

  it("does not claim a review waiting over a restart went wrong", async () => {
    // Restarted: no run, and a review started on a commit it never recorded.
    seed({ review_head_sha: HEAD });
    const ui = await render();
    expect(ui.textContent).toContain("Review didn't finish");
    expect(ui.textContent).not.toMatch(/fail/i);
  });

  it("names a review workspace whose progress nobody knows", async () => {
    seed({});
    const ui = await render();
    expect(openLink(ui)!.getAttribute("aria-label")).toBe(
      "Open workspace review-1: Review workspace",
    );
    expect(main(ui)!.textContent).toBe("Review again");
  });

  const reviewed = { reviewed_sha: HEAD, reviewed_at: "2026-12-21 12:00:00" };

  it("4: says when, and that nothing is new", async () => {
    seed(reviewed);
    const ui = await render();
    expect(ui.textContent).toContain("Reviewed yesterday, nothing new");
    expect(glyph(ui)).toBe("done");
    expect(main(ui)).toBeUndefined();
    await actUi(() => vi.advanceTimersByTime(24 * 3_600_000));
    expect(ui.textContent).toContain("Reviewed 2 days ago, nothing new");
  });

  it("4: a sleeping workspace shows asleep", async () => {
    seed(reviewed, { sleeping: true });
    expect(glyph(await render())).toBe("sleeping");
  });

  it("4: without a head, claims no more than the date", async () => {
    seed({ ...reviewed, reviewed_at: "2026-12-01 12:00:00" });
    const ui = await render(pr(1, { head_sha: null }));
    expect(ui.textContent).toContain("Reviewed Dec 1");
    expect(ui.textContent).not.toContain("nothing new");
  });

  const changed = (over: object) => ({
    workspace_id: "review-1",
    number: 1,
    reviewed_sha: OLD,
    head_sha: HEAD,
    ...over,
  });

  it.each([
    [[changed({ status: "counted", count: 3 })], "Review 3 new commits"],
    [[changed({ status: "counted", count: 1 })], "Review 1 new commit"],
    [[changed({ status: "not_countable" })], "Review new changes"],
    [[], "Review new changes"],
  ])("5: offers what is new (%#)", async (changes, label) => {
    seed({ reviewed_sha: OLD });
    const ui = await render(pr(1), changes);
    expect(main(ui)!.textContent).toBe(label);
    // The workspace stays one click away.
    expect(openLink(ui)).toBeDefined();
  });

  it("6: offers another review once the workspace is archived", async () => {
    seed({ ...reviewed, reviewed_at: "2026-12-10 12:00:00" }, { status: "Archived" });
    const ui = await render();
    expect(main(ui)!.textContent).toBe("Review again");
    expect(ui.textContent).toContain("You reviewed this Dec 10");
    expect(openLink(ui)).toBeUndefined();
  });

  it("6: counts your review on the provider", async () => {
    const ui = await render(
      pr(1, {
        latest_reviews: [{ login: "Me", state: "APPROVED", submitted_at: "2026-12-22T01:00:00Z" }],
      }),
    );
    expect(ui.textContent).toMatch(/You reviewed this (today|yesterday)/);
    expect(main(ui)!.textContent).toBe("Review again");
  });

  it("7: links your own workspace on the branch", async () => {
    useAppStore.setState({ workspaces: [workspace("mine", { branch_name: "feat/1" })] });
    const ui = await render();
    expect(openLink(ui)!.getAttribute("aria-label")).toBe("Open workspace mine: Your workspace");
    expect(main(ui)).toBeUndefined();
  });
});

describe("notes", () => {
  it.each([true, null, undefined])("says a fork's code is held back (is_fork %s)", async (is_fork) => {
    const ui = await render(pr(1, { is_fork }));
    expect(ui.textContent).toContain("Its code won't run until you allow it");
    expect(main(ui)!.textContent).toBe("Review");
  });

  it("drops the note once the code is allowed, and never says it of yours", async () => {
    seed({ review_run: run("running") }, { code_trust: "trusted" });
    expect((await render(pr(1, { is_fork: true }))).textContent).not.toContain("won't run");
    expect((await render(pr(1))).textContent).not.toContain("won't run");
  });

  it("says quietly that setup was skipped", async () => {
    seed({ review_run: run("running") });
    useAppStore.setState({ reviewSetupSkipped: { "review-1": true } });
    expect((await render()).textContent).toContain("Setup script not run");
  });
});

describe("starting a review", () => {
  it("is pending at once, selects nothing, and a double click starts one", async () => {
    const calls = deferred();
    const ui = await render();
    const button = main(ui)!;
    await actUi(() => {
      button.click();
      button.click();
    });
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(1);
    expect(backend.createReviewWorkspace).toHaveBeenCalledWith({ repoId: "repo-1", number: 1 });
    expect(ui.textContent).toContain("Starting review…");
    expect(main(ui)).toBeUndefined();
    expect(ui.contains(document.activeElement)).toBe(true);

    // The backend's events arrive before the call returns.
    await actUi(() => {
      useAppStore.getState().addWorkspace(workspace("review-1"));
      useAppStore.getState().setWorkspaceScmLink(link("review-1"));
    });
    expect(ui.textContent).toContain("Starting review…");
    expect(main(ui)).toBeUndefined();
    // The second click of a double click landing on the new link.
    await click(openLink(ui)!, 2);
    expect(selectWorkspace).not.toHaveBeenCalled();

    await actUi(() => calls[0].resolve(result(1)));
    expect(selectWorkspace).not.toHaveBeenCalled();
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
    expect(useAppStore.getState().reviewLaunches).toEqual({});
  });

  it("starts three at once, and a failure stays on its row", async () => {
    const calls = deferred();
    const { container: ui } = await renderUi(
      <>
        {[1, 2, 3].map((n) => (
          <div key={n} data-row={n}>
            {slot(pr(n))}
          </div>
        ))}
      </>,
    );
    const row = (n: number) => ui.querySelector<HTMLElement>(`[data-row="${n}"]`)!;
    for (const n of [1, 2, 3]) await click(main(row(n))!);
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(3);
    await actUi(() => calls[1].reject("Could not look up pull request #2: no network"));
    expect(row(2).querySelector('[role="alert"]')!.textContent).toBe(
      "Couldn't start the review: Could not look up pull request #2: no network",
    );
    expect(main(row(2))!.textContent).toBe("Try again");
    for (const n of [1, 3]) {
      expect(row(n).textContent).toContain("Starting review…");
      expect(row(n).querySelector('[role="alert"]')).toBeNull();
    }
    await click(main(row(2))!);
    expect(backend.createReviewWorkspace).toHaveBeenLastCalledWith({ repoId: "repo-1", number: 2 });
  });

  it("tries again with what was asked", async () => {
    const args = { repoId: "repo-1", number: 1, note: "retries" };
    useAppStore.setState({
      reviewLaunches: {
        "repo-1#1": {
          status: "failed",
          failure: { kind: "error", message: "x" },
          args,
          failedAt: 0,
        },
      },
    });
    backend.createReviewWorkspace.mockResolvedValue(result(1));
    await click(main(await render())!);
    expect(backend.createReviewWorkspace).toHaveBeenCalledWith(args);
  });

  it("keeps the reason on a workspace whose review failed to start, until another starts", async () => {
    seed({ reviewed_sha: OLD });
    backend.createReviewWorkspace.mockRejectedValue("The worktree is missing.");
    const ui = await render();
    await click(main(ui)!);
    expect(ui.textContent).toContain("The worktree is missing.");
    expect(openLink(ui)).toBeDefined();
    await actUi(() =>
      useAppStore.getState().setWorkspaceScmLink(
        link("review-1", {
          reviewed_sha: OLD,
          review_run: run("running", { started_at: "2026-12-22T12:00:30Z" }),
        }),
      ),
    );
    expect(useAppStore.getState().reviewLaunches).toEqual({});
    expect(ui.textContent).not.toContain("The worktree is missing.");
  });
});

describe("busy, own workspace and child requests", () => {
  it("stays pending on a row that left the page and came back", async () => {
    const calls = deferred();
    await click(main(await render())!);
    await cleanupUi();
    const ui = await render();
    expect(ui.textContent).toContain("Starting review…");
    await actUi(() => calls[0].resolve(result(1)));
    expect(useAppStore.getState().reviewLaunches).toEqual({});
    expect(openLink(ui)).toBeDefined();
  });

  it("shows a busy workspace's reason and retries with what was asked", async () => {
    seed({ reviewed_sha: OLD });
    backend.createReviewWorkspace.mockResolvedValue({
      ...result(1),
      outcome: "already_running",
      link: link("review-1", { reviewed_sha: OLD }),
    });
    const ui = await render();
    await click(main(ui)!);
    expect(ui.querySelector('[role="alert"]')!.textContent).toBe(
      "This review's workspace is busy with another task. Try again when it finishes.",
    );
    expect(main(ui)!.textContent).toBe("Try again");
    await click(main(ui)!);
    expect(backend.createReviewWorkspace).toHaveBeenCalledTimes(2);
    expect(backend.createReviewWorkspace).toHaveBeenLastCalledWith({
      repoId: "repo-1",
      number: 1,
    });
  });

  it("lets a workspace of your own win over an old failure, and forgets it", async () => {
    useAppStore.setState({
      reviewLaunches: {
        "repo-1#1": {
          status: "failed",
          failure: { kind: "error", message: "no network" },
          args: { repoId: "repo-1", number: 1 },
          failedAt: 0,
        },
      },
      workspaces: [workspace("mine", { branch_name: "feat/1" })],
    });
    const ui = await render();
    expect(ui.textContent).toContain("Your workspace");
    expect(ui.querySelector('[role="alert"]')).toBeNull();
    expect(useAppStore.getState().reviewLaunches).toEqual({});
  });

  it.each([
    ["Bash", "Waiting for your approval"],
    ["AskUserQuestion", "Has a question for you"],
    ["ExitPlanMode", "Has a plan for you to approve"],
  ])("words a child agent's %s request", async (tool_name, text) => {
    seed({ review_run: run("waiting") });
    useAppStore.setState({
      sessionsByWorkspace: {
        "review-1": [session({ needs_attention: true, attention_kind: "Ask" })],
      },
    });
    const id = useAppStore.getState().sessionsByWorkspace["review-1"][0].id;
    useAppStore.setState({
      subagentControls: {
        [subagentSessionKey(null, id)]: [{ tool_use_id: "t", tool_name, input: {} }],
      },
    });
    expect((await render()).textContent).toContain(text);
  });
});
