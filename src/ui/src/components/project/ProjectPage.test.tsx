// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const tauri = vi.hoisted(() => ({
  getScmProvider: vi.fn<(repoId: string) => Promise<string | null>>(),
  getRepoWebUrl: vi.fn<(repoId: string) => Promise<string | null>>(),
  openUrl: vi.fn<(url: string) => Promise<void>>(),
  restoreWorkspace: vi.fn<(id: string) => Promise<string>>(),
}));

vi.mock("../../services/tauri", () => tauri);
vi.mock("./RepoPullRequestsSection", () => ({
  RepoPullRequestsSection: () => <div data-testid="prs" />,
}));
vi.mock("./RepoIssuesSection", () => ({
  RepoIssuesSection: () => <div data-testid="issues" />,
}));
vi.mock("../factory/dashboard/FactoriesTile", () => ({
  FactoriesTile: ({ repositoryId }: { repositoryId?: string }) => (
    <div data-testid="factories-tile" data-repo={repositoryId ?? ""} />
  ),
}));

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import type { Repository } from "../../types/repository";
import type { Workspace } from "../../types/workspace";
import type { DashboardEntry } from "../dashboard/dashboardModel";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { ProjectPage } from "./ProjectPage";

function makeRepo(overrides: Partial<Repository> = {}): Repository {
  return {
    id: "r1",
    path: "/tmp/alpha",
    name: "alpha",
    path_slug: "alpha",
    icon: null,
    created_at: "2026-01-01T00:00:00Z",
    setup_script: null,
    custom_instructions: null,
    sort_order: 0,
    branch_rename_preferences: null,
    setup_script_auto_run: false,
    archive_script: null,
    archive_script_auto_run: false,
    base_branch: "main",
    default_remote: null,
    required_inputs: null,
    path_valid: true,
    remote_connection_id: null,
    ...overrides,
  };
}

function makeWorkspace(id: string, status: Workspace["status"]): Workspace {
  return {
    id,
    repository_id: "r1",
    name: `ws-${id}`,
    branch_name: `branch-${id}`,
    worktree_path: null,
    status,
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

const entry = (id: string, status: DashboardEntry["status"]): DashboardEntry => ({
  id,
  name: `ws-${id}`,
  branch: `branch-${id}`,
  repoId: "r1",
  repoName: "alpha",
  status,
  lastUsed: "2026-01-01T00:00:00Z",
});

function page(repo = makeRepo(), entries: DashboardEntry[] = []) {
  return (
    <ProjectPage
      repo={repo}
      entries={entries}
      needsYou={[]}
      creating={false}
      onCreateWorkspace={vi.fn()}
      onAddRepository={vi.fn()}
      onOpenWorkspace={vi.fn()}
    />
  );
}

const tabs = (el: HTMLElement) => [
  ...el.querySelectorAll<HTMLButtonElement>('[aria-label="Project lists"] [role="tab"]'),
];
const press = (target: HTMLElement, key: string) =>
  actUi(() => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
  });

beforeEach(() => {
  tauri.getScmProvider.mockReset().mockResolvedValue("github");
  tauri.getRepoWebUrl.mockReset().mockResolvedValue("https://github.com/o/alpha");
  tauri.openUrl.mockReset().mockResolvedValue(undefined);
  useAppStore.setState({
    workspaces: [makeWorkspace("old", "Archived")],
    factories: [],
    repoPullRequestsByRepoId: {},
    projectViewIssuesPrsEnabled: false,
    defaultBranches: {},
  });
});

afterEach(async () => {
  await cleanupUi();
});

describe("ProjectPage", () => {
  it("shows the header, the PR list and no issues by default", async () => {
    const { container } = await renderUi(page());
    expect(container.querySelector("h1")?.textContent).toBe("alpha");
    expect(container.querySelectorAll("h1")).toHaveLength(1);
    expect(container.textContent).toContain("/tmp/alpha· branches from main");
    expect(container.querySelector('[data-testid="prs"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="issues"]')).toBeNull();
    expect(container.querySelector('[data-testid="factories-tile"]')?.getAttribute("data-repo")).toBe("r1");

    const open = container.querySelector<HTMLButtonElement>('[aria-label="Open on GitHub"]');
    await actUi(() => open?.click());
    expect(tauri.openUrl).toHaveBeenCalledWith("https://github.com/o/alpha");
  });

  it("lists issues only when the setting is on", async () => {
    useAppStore.setState({ projectViewIssuesPrsEnabled: true });
    const { container } = await renderUi(page());
    expect(container.querySelector('[data-testid="issues"]')).not.toBeNull();
  });

  it("moves between tabs with the arrow, Home and End keys", async () => {
    const { container } = await renderUi(page());
    const [prs, archived] = tabs(container);
    expect(prs.getAttribute("aria-selected")).toBe("true");
    expect(prs.tabIndex).toBe(0);
    expect(archived.tabIndex).toBe(-1);
    expect(archived.textContent).toBe("Archived workspaces1");

    await press(prs, "ArrowRight");
    expect(archived.getAttribute("aria-selected")).toBe("true");
    expect(document.activeElement).toBe(archived);
    const panel = container.querySelector('[role="tabpanel"]');
    expect(panel?.getAttribute("aria-labelledby")).toBe(archived.id);
    expect(panel?.textContent).toContain("ws-old");
    expect(container.querySelector('[data-testid="prs"]')).toBeNull();

    await press(archived, "ArrowRight");
    expect(document.activeElement).toBe(prs);
    await press(prs, "End");
    expect(document.activeElement).toBe(archived);
    await press(archived, "Home");
    expect(prs.getAttribute("aria-selected")).toBe("true");
  });

  it("badges the PR tab from the fetched list", async () => {
    useAppStore.getState().setRepoPullRequests("r1", "open", {
      pull_requests: [],
      scope: "open",
      fetched_at: "2026-01-01T00:00:00Z",
      error: null,
      unsupported: false,
      provider: "github",
    });
    const { container } = await renderUi(page());
    expect(tabs(container)[0].textContent).toBe("Pull requests0");
  });

  it("shows the start card when there are no active workspaces", async () => {
    const { container } = await renderUi(page());
    expect(container.textContent).toContain("Start a workspace in alpha.");
    expect(container.textContent).not.toContain("Active workspaces");
    expect(tabs(container)).toHaveLength(2);
  });

  it("orders the strip as given, summarizes it and expands on Show all", async () => {
    const entries = [
      entry("a", "needs-you"),
      entry("b", "running"),
      entry("c", "running"),
      entry("d", "done"),
      entry("e", "idle"),
    ];
    const { container } = await renderUi(page(makeRepo(), entries));
    const names = () =>
      [...container.querySelectorAll("li button")]
        .map((b) => b.textContent?.match(/ws-[a-e]/)?.[0])
        .filter(Boolean);
    expect(container.textContent).toContain("1 needs you, 2 running");
    expect(container.textContent).not.toContain("Start a workspace in");
    expect(names()).toEqual(["ws-a", "ws-b", "ws-c", "ws-d"]);
    const showAll = [...container.querySelectorAll("button")].find(
      (b) => b.textContent === "Show all 5",
    );
    await actUi(() => showAll?.click());
    expect(names()).toEqual(["ws-a", "ws-b", "ws-c", "ws-d", "ws-e"]);
  });

  it("hints instead of loading PRs when there is no provider", async () => {
    tauri.getScmProvider.mockResolvedValue(null);
    const { container } = await renderUi(page());
    expect(container.textContent).toContain("No source control provider was found");
    expect(container.querySelector('[data-testid="prs"]')).toBeNull();
    expect(container.querySelector('[aria-label^="Open"]')).toBeNull();
  });

  it("makes no local SCM lookups for a remote project", async () => {
    const { container } = await renderUi(page(makeRepo({ remote_connection_id: "srv" })));
    expect(container.textContent).toContain("aren't available for remote projects");
    expect(tauri.getScmProvider).not.toHaveBeenCalled();
    expect(tauri.getRepoWebUrl).not.toHaveBeenCalled();
    expect(container.querySelector('[data-testid="prs"]')).toBeNull();
    await press(tabs(container)[0], "ArrowRight");
    expect(container.textContent).not.toContain("Clean up");
  });
});
