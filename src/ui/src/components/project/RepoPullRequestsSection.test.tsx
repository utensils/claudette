// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  openUrl: vi.fn<(url: string) => Promise<void>>(),
}));

vi.mock("../../services/tauri", () => tauri);
vi.mock("../../hooks/useRepoOpenPullRequests", () => ({
  useRepoOpenPullRequests: vi.fn(),
}));
vi.mock("../../services/tauri/reviewState", () => ({
  listReviewChanges: vi.fn().mockResolvedValue([]),
}));
vi.mock("../../hooks/useCreateWorkspace", () => ({
  createWorkspaceOrchestrated: vi.fn().mockResolvedValue(null),
}));

import "../../i18n";
import { listReviewChanges } from "../../services/tauri/reviewState";
import { useRepoOpenPullRequests } from "../../hooks/useRepoOpenPullRequests";
import { useAppStore } from "../../stores/useAppStore";
import type {
  PullRequest,
  PullRequestScope,
  RepoPullRequestsPayload,
} from "../../types/plugin";
import type { Workspace } from "../../types/workspace";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { RepoPullRequestsSection } from "./RepoPullRequestsSection";

const NOW = new Date("2026-12-22T12:00:00Z");
const refresh = vi.fn(async () => {});
let payloads: Partial<Record<PullRequestScope, RepoPullRequestsPayload>>;

function makePr(n: number, over: Partial<PullRequest> = {}): PullRequest {
  return {
    number: n,
    title: `PR ${n}`,
    url: `https://example.com/pull/${n}`,
    state: "open",
    author: "octocat",
    branch: `feat/${n}`,
    base: "main",
    draft: false,
    ci_status: null,
    ...over,
  };
}

function payload(
  scope: PullRequestScope,
  prs: PullRequest[],
  over: Partial<RepoPullRequestsPayload> = {},
): RepoPullRequestsPayload {
  return {
    pull_requests: prs,
    scope,
    fetched_at: new Date(NOW.getTime() - 20_000).toISOString(),
    error: null,
    unsupported: false,
    provider: "scm-github",
    hit_limit: false,
    current_user: "me",
    ...over,
  };
}

function setOpen(prs: PullRequest[], over: Partial<RepoPullRequestsPayload> = {}) {
  payloads.open = payload("open", prs, over);
}

const render = async () =>
  (await renderUi(<RepoPullRequestsSection repoId="repo-1" />)).container;

const rowTitles = (ui: HTMLElement) =>
  [...ui.querySelectorAll('tbody th [role="link"]')].map((el) => el.textContent);

const radios = (ui: HTMLElement) =>
  [...ui.querySelectorAll<HTMLButtonElement>('[role="radio"]')];

const button = (ui: HTMLElement, text: string) =>
  [...ui.querySelectorAll("button")].find((b) => b.textContent === text);

async function change(el: HTMLInputElement | HTMLSelectElement, value: string) {
  const proto = el instanceof HTMLSelectElement ? HTMLSelectElement : HTMLInputElement;
  await actUi(() => {
    Object.getOwnPropertyDescriptor(proto.prototype, "value")?.set?.call(el, value);
    el.dispatchEvent(new Event(el instanceof HTMLSelectElement ? "change" : "input", { bubbles: true }));
  });
}

beforeEach(() => {
  vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
  payloads = { review_requested: payload("review_requested", []) };
  refresh.mockClear();
  tauri.openUrl.mockReset().mockResolvedValue(undefined);
  vi.mocked(useRepoOpenPullRequests).mockImplementation((repoId, scope) => ({
    payload: repoId ? payloads[scope] : undefined,
    isStale: false,
    loading: false,
    refresh,
  }));
  useAppStore.setState({ workspaceScmLinks: {}, workspaces: [] });
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
});

describe("filters and counts", () => {
  const prs = [
    makePr(1, { author: "me", labels: [{ name: "bug", color: "ff0000" }] }),
    makePr(2, { author: "tess" }),
    makePr(3, { author: "jonas" }),
  ];

  it("counts each filter and switches between them", async () => {
    setOpen(prs);
    payloads.review_requested = payload("review_requested", [prs[1], prs[2]]);
    const ui = await render();
    expect(radios(ui).map((r) => r.textContent)).toEqual([
      "All open3",
      "Needs my review2",
      "Mine1",
    ]);
    await actUi(() => radios(ui)[1].click());
    expect(rowTitles(ui)).toEqual(["PR 2", "PR 3"]);
    await actUi(() => radios(ui)[2].click());
    expect(rowTitles(ui)).toEqual(["PR 1"]);
  });

  it("asks the provider for Mine when the login is unknown", async () => {
    setOpen(prs, { current_user: null });
    payloads.review_requested = payload("review_requested", [], { current_user: null });
    payloads.mine = payload("mine", [prs[2]], { current_user: null });
    const ui = await render();
    await actUi(() => radios(ui)[2].click());
    expect(rowTitles(ui)).toEqual(["PR 3"]);
    expect(radios(ui)[2].textContent).toBe("Mine1");
  });

  it("narrows by label, person and search, and can clear them", async () => {
    setOpen(prs);
    const ui = await render();
    const [label, person] = ui.querySelectorAll("select");
    await change(label, "bug");
    expect(rowTitles(ui)).toEqual(["PR 1"]);
    await change(label, "");
    await change(person, "tess");
    expect(rowTitles(ui)).toEqual(["PR 2"]);
    await change(ui.querySelector("input")!, "nothing like this");
    expect(ui.textContent).toContain("No pull requests match these filters");
    await actUi(() => button(ui, "Clear filters")!.click());
    expect(rowTitles(ui)).toHaveLength(3);
  });

  it("offers all open when nothing needs your review", async () => {
    setOpen(prs);
    const ui = await render();
    await actUi(() => radios(ui)[1].click());
    expect(ui.textContent).toContain("Nothing needs your review");
    expect(ui.textContent).toContain("3 other pull requests are open.");
    await actUi(() => button(ui, "Show all open")!.click());
    expect(rowTitles(ui)).toHaveLength(3);
  });
});

describe("limits", () => {
  const many = Array.from({ length: 50 }, (_, i) => makePr(i + 1));

  it("says the list was cut off and does not present 50 as the total", async () => {
    setOpen(many, { hit_limit: true });
    const ui = await render();
    expect(radios(ui)[0].textContent).toBe("All open50+");
    expect(ui.textContent).toContain("Showing the 50 most recently opened");
  });

  it("shows ten rows plus any with a workspace until expanded", async () => {
    setOpen(many);
    useAppStore.setState({
      workspaces: [{ id: "w1", name: "review-40", status: "Active" } as Workspace],
      workspaceScmLinks: {
        w1: {
          workspace_id: "w1",
          repo_id: "repo-1",
          kind: "pr",
          number: 40,
          url: "",
          title: "",
          created_at: "2026-01-01 00:00:00",
        },
      },
    });
    const ui = await render();
    expect(rowTitles(ui)).toHaveLength(11);
    expect(ui.querySelector('[aria-label="Open workspace review-40: Your workspace"]')).toBeTruthy();
    await actUi(() => button(ui, "Show all (50)")!.click());
    expect(rowTitles(ui)).toHaveLength(50);
  });
});

describe("stale and error states", () => {
  const failed = { error: "rate limited", fetched_at: "2026-12-22T11:48:00Z" };

  it("keeps the old rows and says how old they are", async () => {
    setOpen([makePr(10)], failed);
    const ui = await render();
    expect(rowTitles(ui)).toEqual(["PR 10"]);
    expect(ui.textContent).toContain("Couldn't refresh");
    expect(ui.textContent).toContain("Showing pull requests from 12m ago.");
    await actUi(() => button(ui, "Retry")!.click());
    expect(refresh).toHaveBeenCalled();
  });

  it("claims no age for old rows whose fetch time is unknown", async () => {
    setOpen([makePr(10)], { error: "rate limited", fetched_at: "" });
    const ui = await render();
    expect(ui.textContent).toContain("from an earlier refresh");
    expect(ui.textContent).not.toContain("ago");
    expect(ui.textContent).not.toContain("Could not load");
  });

  it("stops the age timer while Settings covers the page", async () => {
    vi.useFakeTimers({ now: NOW, toFake: ["Date", "setInterval", "clearInterval"] });
    setOpen([makePr(1)]);
    await render();
    expect(vi.getTimerCount()).toBe(1);
    await actUi(() => useAppStore.setState({ settingsOpen: true }));
    expect(vi.getTimerCount()).toBe(0);
    await actUi(() => useAppStore.setState({ settingsOpen: false }));
    expect(vi.getTimerCount()).toBe(1);
  });

  it("shows only the error when nothing is cached", async () => {
    setOpen([], failed);
    const ui = await render();
    expect(ui.textContent).toContain("Could not load pull requests.");
    expect(ui.textContent).not.toContain("ago");
    expect(radios(ui)[0].textContent).toBe("All open");
  });

  it("says how to sign in", async () => {
    setOpen([], { error: "CLI tool 'gh' is not authenticated" });
    const ui = await render();
    expect(ui.textContent).toContain("GitHub isn't signed in");
    expect(ui.textContent).toContain("gh auth login");
  });

  it("dates the rows and refreshes on demand", async () => {
    setOpen([makePr(1)]);
    const ui = await render();
    expect(ui.textContent).toContain("Updated 20s ago");
    await actUi(() =>
      ui.querySelector<HTMLButtonElement>('[aria-label="Refresh pull requests"]')!.click(),
    );
    expect(refresh).toHaveBeenCalled();
  });
});

describe("review state", () => {
  it("counts new commits once per list and puts the number on the row", async () => {
    const reviewed = "a".repeat(40);
    const head = "b".repeat(40);
    vi.mocked(listReviewChanges).mockClear().mockResolvedValue([
      {
        workspace_id: "w1",
        number: 42,
        reviewed_sha: reviewed,
        head_sha: head,
        status: "counted",
        count: 3,
      },
    ]);
    setOpen([makePr(42, { head_sha: head, is_fork: false })]);
    useAppStore.setState({
      workspaces: [{ id: "w1", name: "review-42", status: "Active" } as Workspace],
      workspaceScmLinks: {
        w1: {
          workspace_id: "w1",
          repo_id: "repo-1",
          kind: "pr",
          number: 42,
          url: "",
          title: "",
          created_at: "2026-01-01 00:00:00",
          purpose: "review",
          reviewed_sha: reviewed,
        },
      },
    });
    const ui = await render();
    expect(ui.textContent).toContain("Review 3 new commits");
    expect(listReviewChanges).toHaveBeenCalledTimes(1);

    // A refresh of the list asks again, with the same heads.
    vi.mocked(listReviewChanges).mockResolvedValue([
      {
        workspace_id: "w1",
        number: 42,
        reviewed_sha: reviewed,
        head_sha: head,
        status: "counted",
        count: 4,
      },
    ]);
    setOpen([makePr(42, { head_sha: head, is_fork: false })], {
      fetched_at: "2026-12-22T13:00:00Z",
    });
    // The list's hook is mocked here: any store change renders it again.
    await actUi(() =>
      useAppStore.setState((st) => ({ workspaces: [...st.workspaces] })),
    );
    expect(listReviewChanges).toHaveBeenCalledTimes(2);
    expect(ui.textContent).toContain("Review 4 new commits");
  });

  it("keeps the newer count when an older one answers late", async () => {
    const reviewed = "a".repeat(40);
    const head = "b".repeat(40);
    const counted = (count: number) => ({
      workspace_id: "w1",
      number: 42,
      reviewed_sha: reviewed,
      head_sha: head,
      status: "counted" as const,
      count,
    });
    let answerFirst!: (changes: ReturnType<typeof counted>[]) => void;
    vi.mocked(listReviewChanges)
      .mockClear()
      .mockImplementationOnce(() => new Promise((r) => (answerFirst = r)))
      .mockResolvedValue([counted(4)]);
    setOpen([makePr(42, { head_sha: head, is_fork: false })]);
    useAppStore.setState({
      workspaces: [{ id: "w1", name: "review-42", status: "Active" } as Workspace],
      workspaceScmLinks: {
        w1: {
          workspace_id: "w1",
          repo_id: "repo-1",
          kind: "pr",
          number: 42,
          url: "",
          title: "",
          created_at: "2026-01-01 00:00:00",
          purpose: "review",
          reviewed_sha: reviewed,
        },
      },
    });
    const ui = await render();
    setOpen([makePr(42, { head_sha: head, is_fork: false })], {
      fetched_at: "2026-12-22T13:00:00Z",
    });
    await actUi(() =>
      useAppStore.setState((st) => ({ workspaces: [...st.workspaces] })),
    );
    expect(ui.textContent).toContain("Review 4 new commits");
    await actUi(() => answerFirst([counted(3)]));
    expect(ui.textContent).toContain("Review 4 new commits");
  });
});

describe("rows", () => {
  it("renders an old cached row with blank cells", async () => {
    setOpen([
      makePr(42, {
        labels: [],
        assignees: [],
        requested_reviewers: [],
        latest_reviews: [],
        review_decision: null,
        updated_at: null,
        head_sha: null,
        is_fork: null,
      }),
    ]);
    const ui = await render();
    const cells = [...ui.querySelectorAll("tbody td")].map((td) => td.textContent);
    // The last cell offers a review. A head of unknown origin counts as a fork.
    expect(cells.slice(1)).toEqual([
      "",
      "",
      "ReviewIts code won't run until you allow it",
    ]);
    expect(ui.textContent).not.toContain("From a fork");
    expect(ui.textContent).not.toContain("Nobody assigned");
  });

  it("names the state, the people and the fork", async () => {
    setOpen([
      makePr(1, {
        author: "mira",
        is_fork: true,
        failing_checks: 2,
        ci_status: "pending",
        latest_reviews: [{ login: "jonas", state: "APPROVED", submitted_at: null }],
        requested_reviewers: [{ login: "me", name: null, kind: "user" }],
      }),
      makePr(2, { state: "draft", draft: true }),
    ]);
    const ui = await render();
    for (const name of ["Open", "Draft", "mira, author", "jonas, approved", "you, review requested"]) {
      expect(ui.querySelector(`[aria-label="${name}"]`), name).toBeTruthy();
    }
    expect(ui.textContent).toContain("From a fork");
    expect(ui.textContent).toContain("2 checks failing");
    expect(ui.textContent).toContain("Your review requested");
    expect(ui.textContent).toContain("1 approval");
  });

  it("puts only a valid label colour in a style", async () => {
    setOpen([
      makePr(1, {
        labels: [
          { name: "ok", color: "00ff00" },
          { name: "evil", color: "0;background:url(x)" },
        ],
      }),
    ]);
    const ui = await render();
    const styled = [...ui.querySelectorAll("tbody [style]")].map((el) => el.getAttribute("style"));
    expect(styled.join()).toContain(`#${"00ff00"}`);
    expect(styled.join()).not.toContain("url(");
  });

  it("shows a GitLab row without claiming who is waiting", async () => {
    setOpen([
      makePr(1, {
        updated_at: "2026-12-22T11:00:00Z",
        requested_reviewers: [{ login: "jonas", name: null, kind: "user" }],
      }),
    ]);
    const ui = await render();
    expect(ui.textContent).toContain("Has reviewers");
    expect(ui.textContent).not.toContain("Waiting on review");
    expect(ui.querySelector('[aria-label="jonas, reviewer"]')).toBeTruthy();
  });

  it("counts seconds for a review under a minute old", async () => {
    setOpen([
      makePr(1, {
        review_decision: "CHANGES_REQUESTED",
        latest_reviews: [
          {
            login: "tess",
            state: "CHANGES_REQUESTED",
            submitted_at: new Date(NOW.getTime() - 30_000).toISOString(),
          },
        ],
      }),
    ]);
    const ui = await render();
    expect(ui.textContent).toContain("by tess, 30s ago");
  });

  it("links only a web URL and lets the title pick its direction", async () => {
    setOpen([makePr(1, { url: "javascript:alert(1)" }), makePr(2)]);
    const ui = await render();
    const titles = [...ui.querySelectorAll("tbody th [dir]")];
    expect(titles.map((el) => [el.getAttribute("dir"), el.getAttribute("role")])).toEqual([
      ["auto", null],
      ["auto", "link"],
    ]);
  });

  it("opens the PR from its title link", async () => {
    setOpen([makePr(10)]);
    const ui = await render();
    await actUi(() => ui.querySelector<HTMLButtonElement>('tbody [role="link"]')!.click());
    expect(tauri.openUrl).toHaveBeenCalledWith("https://example.com/pull/10");
  });

  it("keeps the context menu", async () => {
    setOpen([makePr(10)]);
    const ui = await render();
    await actUi(() => {
      ui.querySelector("tbody tr")!.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, clientX: 5, clientY: 5 }),
      );
    });
    const menu = document.body.textContent ?? "";
    for (const item of [
      "Open in browser",
      "Copy URL",
      "New workspace in this repo",
      "Send to new workspace",
    ]) {
      expect(menu).toContain(item);
    }
  });
});
