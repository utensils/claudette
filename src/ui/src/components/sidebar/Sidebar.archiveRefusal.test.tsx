// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Repository } from "../../types";

const mocks = vi.hoisted(() => ({
  archiveWorkspace: vi.fn(),
  restoreWorkspace: vi.fn(),
  getRepoConfig: vi.fn(),
  confirmEndsWorkflowRuns: vi.fn(async () => true),
}));

vi.mock("../workflows/run/confirmEndsRuns", () => mocks);

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) => (opts ? `${key}${JSON.stringify(opts)}` : key),
  }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));
vi.mock("../layout/UpdateBanner", () => ({ UpdateBanner: () => null }));
vi.mock("./HelpMenu", () => ({ HelpMenu: () => null }));
vi.mock("./SidebarNav", () => ({ SidebarNav: () => null }));
vi.mock("./RemoteSections", () => ({ RemoteSections: () => null }));
vi.mock("./MyMachines", () => ({ MyMachines: () => null }));
vi.mock("../shared/RepoIcon", () => ({ RepoIcon: () => null }));
vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import { Sidebar } from "./Sidebar";
import { makeWorkspace } from "./sidebarTreeFixtures";

const repo = {
  id: "repo-1",
  name: "claudette",
  path: "/tmp/claudette",
  path_valid: true,
  remote_connection_id: null,
  icon: null,
  archive_script: null,
  archive_script_auto_run: false,
} as unknown as Repository;

let root: Root;
let container: HTMLElement;

async function archiveFromMenu() {
  await act(async () => {
    root.render(<Sidebar />);
  });
  const row = [...container.querySelectorAll<HTMLElement>('[class*="wsName"]')].find(
    (el) => el.textContent === "ship-lead",
  )!;
  await act(async () => {
    row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }));
  });
  const archive = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
    (el) => el.textContent === "archive_workspace",
  )!;
  await act(async () => {
    archive.click();
  });
  await act(async () => {
    await Promise.resolve();
  });
}

describe("Sidebar archive refusal", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    mocks.archiveWorkspace.mockReset();
    mocks.getRepoConfig.mockRejectedValue(new Error("no config"));
    mocks.archiveWorkspace.mockRejectedValue(
      'this is the lead workspace of factory "Ship", which is active; complete or archive the factory first',
    );
    useAppStore.setState({
      repositories: [repo],
      workspaces: [makeWorkspace("lead", { name: "ship-lead" })],
      sidebarGroupBy: "project",
      sidebarRepoFilter: "all",
      sidebarShowArchived: false,
      repoCollapsed: {},
      factoryExpanded: {},
      factories: [],
      tasksByFactory: {},
      sessionsByWorkspace: {},
      selectedWorkspaceId: null,
      toasts: [],
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("tells the owner why, and puts the row back", async () => {
    await archiveFromMenu();

    expect(mocks.archiveWorkspace).toHaveBeenCalledWith("lead");
    const messages = useAppStore.getState().toasts.map((t) => t.message);
    expect(messages).toHaveLength(1);
    expect(messages[0]).toContain("archive_workspace_failed");
    expect(messages[0]).toContain('factory \\"Ship\\"');
    expect(useAppStore.getState().workspaces.find((w) => w.id === "lead")?.status).toBe("Active");
  });

  it("archives nothing when the owner will not stop its workflow", async () => {
    mocks.confirmEndsWorkflowRuns.mockResolvedValueOnce(false);
    await archiveFromMenu();
    expect(mocks.confirmEndsWorkflowRuns).toHaveBeenCalledWith({ kind: "archive", workspace_id: "lead" });
    expect(mocks.archiveWorkspace).not.toHaveBeenCalled();
    expect(useAppStore.getState().workspaces.find((w) => w.id === "lead")?.status).toBe("Active");
  });

  it("tells the owner why a restore failed", async () => {
    mocks.restoreWorkspace.mockRejectedValue("the worktree left at /wt/a is on `mine`, not `a`");
    const archived = makeWorkspace("a", { name: "old", status: "Archived", worktree_path: null });
    useAppStore.setState({ workspaces: [archived], sidebarShowArchived: true });
    await act(async () => root.render(<Sidebar />));
    await act(async () => {
      container.querySelector<HTMLButtonElement>('button[title="restore_workspace"]')!.click();
    });

    const [toast] = useAppStore.getState().toasts;
    expect(toast.message).toContain("restore_workspace_failed");
    expect(toast.message).toContain("/wt/a is on `mine`, not `a`");
  });

  it("asks about the archive script, except for untrusted code, where it won't run", async () => {
    mocks.archiveWorkspace.mockResolvedValue(true);
    useAppStore.setState({
      repositories: [{ ...repo, archive_script: "make clean" }],
      activeModal: null,
    });
    await archiveFromMenu();
    expect(useAppStore.getState().activeModal).toBe("confirmArchiveScript");
    expect(mocks.archiveWorkspace).not.toHaveBeenCalled();

    useAppStore.setState({
      workspaces: [makeWorkspace("lead", { name: "ship-lead", code_trust: "untrusted" })],
      activeModal: null,
    });
    await archiveFromMenu();
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(mocks.archiveWorkspace).toHaveBeenCalledWith("lead");
  });
});
