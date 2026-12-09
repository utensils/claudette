// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Repository } from "../../types";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: { count?: number }) =>
      opts?.count !== undefined ? `${key}:${opts.count}` : key,
  }),
  initReactI18next: { type: "3rdParty", init: () => {} },
}));
vi.mock("../layout/UpdateBanner", () => ({ UpdateBanner: () => null }));
vi.mock("./HelpMenu", () => ({ HelpMenu: () => null }));
vi.mock("./SchedulerButton", () => ({ SchedulerButton: () => null }));
vi.mock("./RemoteSections", () => ({ RemoteSections: () => null }));
vi.mock("./MyMachines", () => ({ MyMachines: () => null }));
vi.mock("../shared/RepoIcon", () => ({ RepoIcon: () => null }));

import { useAppStore } from "../../stores/useAppStore";
import { Sidebar } from "./Sidebar";
import { makeFactory, makeTask, makeWorkspace } from "./sidebarTreeFixtures";

const repo = {
  id: "repo-1",
  name: "claudette",
  path: "/tmp/claudette",
  path_valid: true,
  remote_connection_id: null,
  icon: null,
} as unknown as Repository;

let root: Root;
let container: HTMLElement;

async function render() {
  await act(async () => {
    root.render(<Sidebar />);
  });
}

/** Workspace rows in paint order, by their displayed name. */
function rowNames(): string[] {
  return [...container.querySelectorAll<HTMLElement>('[class*="wsName"]')]
    .filter((el) => !/wsNameText/.test(el.className))
    .map((el) => el.textContent ?? "");
}

function reset(groupBy: "project" | "pr") {
  useAppStore.setState({
    repositories: [repo],
    workspaces: [
      makeWorkspace("plain-a", { name: "plain-a", created_at: "2026-01-01T00:00:00Z" }),
      makeWorkspace("lead", { name: "lead-ws", created_at: "2026-01-02T00:00:00Z" }),
      makeWorkspace("w1", { name: "worker-1", created_at: "2026-01-03T00:00:00Z" }),
      makeWorkspace("plain-b", { name: "plain-b", created_at: "2026-01-04T00:00:00Z" }),
    ],
    sidebarGroupBy: groupBy,
    sidebarRepoFilter: "all",
    sidebarShowArchived: false,
    repoCollapsed: {},
    statusGroupCollapsed: {},
    factoryExpanded: {},
    manualWorkspaceOrderByRepo: {},
    scmSummary: {},
    sessionsByWorkspace: {},
    factories: [],
    tasksByFactory: {},
    runsByFactory: {},
    selectedWorkspaceId: null,
  });
}

function addFactory() {
  useAppStore.setState({
    factories: [makeFactory("f1", "lead", { name: "Build factories" })],
    tasksByFactory: { f1: [makeTask("t1", "f1", "w1", { title: "Sidebar grouping" })] },
  });
}

describe.each(["project", "pr"] as const)("Sidebar with factories (%s mode)", (mode) => {
  beforeEach(() => {
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    reset(mode);
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("paints every workspace as a plain row when the store has no factories", async () => {
    await render();
    expect(rowNames()).toEqual(["plain-a", "lead-ws", "worker-1", "plain-b"]);
    expect(container.textContent).not.toContain("factory_");
  });

  it("shows one collapsed group in place of the lead and its worker", async () => {
    addFactory();
    await render();
    expect(rowNames()).toEqual(["plain-a", "Build factories", "plain-b"]);
    expect(container.textContent).toContain("factory_workspace_count:2");
  });

  it("paints the worker under its lead once the group is expanded", async () => {
    addFactory();
    useAppStore.setState({ factoryExpanded: { f1: true } });
    await render();
    expect(rowNames()).toEqual(["plain-a", "Build factories", "Sidebar grouping", "plain-b"]);
  });

  it("keeps workers out of drag reordering and drags the group by its lead", async () => {
    addFactory();
    useAppStore.setState({ factoryExpanded: { f1: true } });
    await render();
    const draggable = [
      ...container.querySelectorAll<HTMLElement>("[data-sidebar-workspace-id]"),
    ].map((el) => el.dataset.sidebarWorkspaceId);
    expect(draggable).toEqual(mode === "project" ? ["plain-a", "lead", "plain-b"] : []);
  });

  const click = async (el: Element) => {
    await act(async () => {
      el.dispatchEvent(new MouseEvent("click", { bubbles: true }));
    });
  };
  const leadRow = () => container.querySelector<HTMLElement>('[class*="factoryHeader"]')!;

  it("disables Rename on a lead with a reason, and keeps the other menu items", async () => {
    addFactory();
    await render();
    await act(async () => {
      leadRow().dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }),
      );
    });
    const items = [
      ...document.querySelectorAll<HTMLButtonElement>('[data-testid="workspace-context-menu"] [role="menuitem"]'),
    ];
    const rename = items.find((b) => b.textContent?.includes("context_rename_workspace"))!;
    expect(rename.disabled).toBe(true);
    expect(rename.title).toBe("context_rename_factory_lead_disabled");
    expect(items.some((b) => b.textContent?.includes("context_mark_as_unread"))).toBe(true);
    expect(items.some((b) => b.textContent?.includes("archive_workspace") && !b.disabled)).toBe(true);
  });

  it("keeps the ordinary row controls on a lead: archive, unread badge", async () => {
    addFactory();
    useAppStore.setState({ unreadCompletions: new Set(["lead"]) });
    await render();
    expect(leadRow().querySelector('button[title="archive_workspace"]')).not.toBeNull();
    expect(leadRow().className).toMatch(/wsUnread/);
    expect(leadRow().querySelector('[aria-label="status_badge_completed_aria"]')).not.toBeNull();
    useAppStore.setState({ unreadCompletions: new Set() });
  });

  it("offers restore and delete on an archived lead when archived rows are shown", async () => {
    addFactory();
    useAppStore.setState({
      sidebarShowArchived: true,
      workspaces: useAppStore
        .getState()
        .workspaces.map((w) => (w.id === "lead" ? { ...w, status: "Archived" as const } : w)),
    });
    await render();
    expect(leadRow().querySelector('button[title="restore_workspace"]')).not.toBeNull();
    expect(leadRow().querySelector('button[title="delete_workspace"]')).not.toBeNull();
  });

  it("shows an archived worker as a child only while Show archived is on", async () => {
    addFactory();
    useAppStore.setState({
      factoryExpanded: { f1: true },
      sidebarShowArchived: true,
      workspaces: [
        ...useAppStore.getState().workspaces,
        makeWorkspace("w-old", { name: "old-worker", status: "Archived" }),
      ],
      tasksByFactory: {
        f1: [
          makeTask("t1", "f1", "w1", { title: "Sidebar grouping" }),
          makeTask("t2", "f1", "w-old", { title: "Old task", sort_order: 1 }),
        ],
      },
    });
    await render();
    expect(rowNames()).toContain("Old task");
    const archived = [...container.querySelectorAll<HTMLElement>('[class*="wsChild"]')].find(
      (el) => el.textContent?.includes("Old task"),
    )!;
    expect(archived.querySelector('button[title="restore_workspace"]')).not.toBeNull();
    expect(archived.querySelector('button[title="delete_workspace"]')).not.toBeNull();

    useAppStore.setState({ sidebarShowArchived: false });
    await render();
    expect(rowNames()).not.toContain("Old task");
    expect(rowNames()).toContain("Sidebar grouping");
  });

  it("rolls an unread completion up to a collapsed parent and jumps to it", async () => {
    addFactory();
    useAppStore.setState({ unreadCompletions: new Set(["w1"]) });
    await render();
    expect(container.textContent).toContain("factory_unread_pill:1");
    expect(rowNames()).not.toContain("Sidebar grouping");
    await click(container.querySelector('[aria-label="factory_unread_pill_aria"]')!);
    const state = useAppStore.getState();
    expect(state.selectedWorkspaceId).toBe("w1");
    expect(state.factoryExpanded).toEqual({ f1: true });
    useAppStore.setState({ unreadCompletions: new Set() });
  });

  it("truncates long names with an ellipsis-capable element", async () => {
    addFactory();
    useAppStore.setState({ factoryExpanded: { f1: true } });
    await render();
    expect(leadRow().querySelector('[class*="wsNameText"]')?.textContent).toBe("Build factories");
    expect(container.querySelector('[class*="wsChild"] [class*="wsNameText"]')?.textContent).toBe(
      "Sidebar grouping",
    );
  });
});
