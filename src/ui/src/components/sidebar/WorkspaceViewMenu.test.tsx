// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, opts?: { count?: number }) =>
      opts?.count != null ? `${key}:${opts.count}` : key,
  }),
}));

const setAppSetting = vi.fn<(key: string, value: string) => Promise<void>>(() => Promise.resolve());
vi.mock("../../services/tauri", () => ({
  setAppSetting: (key: string, value: string) => setAppSetting(key, value),
}));

import { useAppStore } from "../../stores/useAppStore";
import type { Repository } from "../../types/repository";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { WorkspaceViewMenu } from "./WorkspaceViewMenu";

function repo(id: string): Repository {
  return {
    id,
    path: `/tmp/${id}`,
    name: id,
    path_slug: id,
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
  };
}

function key(target: Element, k: string) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
}

async function openMenu(container: HTMLElement) {
  const button = container.querySelector<HTMLButtonElement>("[aria-controls='workspace-filter-menu']")!;
  button.focus();
  await actUi(() => button.click());
  return { button, panel: container.querySelector<HTMLElement>("#workspace-filter-menu")! };
}

function trigger(container: HTMLElement, id: string) {
  return container.querySelector<HTMLButtonElement>(`[data-submenu-trigger='${id}']`)!;
}

beforeEach(() => {
  setAppSetting.mockClear();
  useAppStore.setState({
    repositories: [repo("repo-a"), repo("repo-b")],
    sidebarGroupBy: "project",
    sidebarSortBy: "manual",
    sidebarRepoFilter: "all",
    sidebarShowArchived: false,
    sidebarHideSleeping: false,
    sidebarHideBaseBranch: false,
    sidebarShowTurnCount: false,
    sidebarShowPrTag: true,
    sidebarShowBranch: true,
    showSidebarRunningCommands: false,
  });
});

afterEach(cleanupUi);

describe("WorkspaceViewMenu", () => {
  it("opens on a level 3 surface with focus on the first row", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    expect(container.querySelector("#workspace-filter-menu")).toBeNull();
    const { panel } = await openMenu(container);
    expect(panel.getAttribute("role")).toBe("dialog");
    expect(panel.getAttribute("data-level")).toBe("3");
    expect(document.activeElement).toBe(trigger(container, "projects"));
    expect(panel.textContent).toContain("view_all_projects");
    expect(panel.textContent).toContain("view_sort_manual");
    expect(panel.textContent).toContain("view_filters");
  });

  it("moves between rows with the arrows without changing the grouping", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    await openMenu(container);
    const projects = trigger(container, "projects");
    await actUi(() => key(projects, "ArrowDown"));
    const groupRadio = document.activeElement as HTMLElement;
    expect(groupRadio.getAttribute("role")).toBe("radio");
    expect(groupRadio.getAttribute("aria-checked")).toBe("true");

    await actUi(() => key(groupRadio, "ArrowDown"));
    expect(document.activeElement).toBe(trigger(container, "sort"));
    expect(useAppStore.getState().sidebarGroupBy).toBe("project");

    // Left / Right still drive the segmented control.
    await actUi(() => key(trigger(container, "sort"), "ArrowUp"));
    await actUi(() => key(document.activeElement!, "ArrowLeft"));
    expect(useAppStore.getState().sidebarGroupBy).toBe("pr");
  });

  it("opens a submenu with Enter, picks with the keyboard, and Escape closes submenu then menu", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    const { button } = await openMenu(container);
    const sort = trigger(container, "sort");
    sort.focus();
    await actUi(() => sort.click());
    expect(sort.getAttribute("aria-expanded")).toBe("true");
    const first = document.activeElement as HTMLElement;
    expect(first.getAttribute("role")).toBe("menuitemradio");
    expect(first.textContent).toBe("view_sort_activity");

    await actUi(() => key(first, "ArrowDown"));
    const recent = document.activeElement as HTMLElement;
    expect(recent.textContent).toBe("view_sort_recent");
    await actUi(() => recent.click());
    expect(useAppStore.getState().sidebarSortBy).toBe("recent");
    // A radio pick closes the submenu and returns to its row.
    expect(document.activeElement).toBe(sort);
    expect(sort.textContent).toContain("view_sort_recent");

    // Escape: first the open submenu, then the menu.
    await actUi(() => key(sort, "ArrowRight"));
    expect(sort.getAttribute("aria-expanded")).toBe("true");
    await actUi(() => key(document.activeElement!, "Escape"));
    expect(sort.getAttribute("aria-expanded")).toBe("false");
    expect(document.activeElement).toBe(sort);
    await actUi(() => key(sort, "Escape"));
    expect(container.querySelector("#workspace-filter-menu")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("marks submenu rows as menu openers", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    await openMenu(container);
    for (const id of ["projects", "sort", "display"]) {
      const row = trigger(container, id);
      expect(row.getAttribute("aria-haspopup")).toBe("menu");
      expect(row.getAttribute("aria-expanded")).toBe("false");
    }
    await actUi(() => trigger(container, "sort").click());
    const sort = trigger(container, "sort");
    expect(sort.getAttribute("aria-expanded")).toBe("true");
    expect(container.querySelector(`#${sort.getAttribute("aria-controls")}`)).not.toBeNull();
  });

  it("keeps Escape from reaching the app's window keydown handlers (stop agent)", async () => {
    // useKeyboardShortcuts listens on window in the bubble phase; Escape
    // there stops the running agent.
    const windowEscape = vi.fn((e: KeyboardEvent) => {
      if (e.key === "Escape") return e;
    });
    window.addEventListener("keydown", windowEscape);
    try {
      const { container } = await renderUi(<WorkspaceViewMenu />);
      await openMenu(container);
      const sort = trigger(container, "sort");
      await actUi(() => sort.click());
      await actUi(() => key(document.activeElement!, "Escape"));
      await actUi(() => key(sort, "Escape"));
      expect(container.querySelector("#workspace-filter-menu")).toBeNull();
      expect(windowEscape).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", windowEscape);
    }
  });

  it("multi-selects projects and goes back to all", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    await openMenu(container);
    await actUi(() => trigger(container, "projects").click());
    const item = (label: string) =>
      Array.from(container.querySelectorAll<HTMLElement>("[role='menuitemcheckbox']")).find(
        (el) => el.textContent === label,
      )!;
    expect(item("view_all_projects").getAttribute("aria-checked")).toBe("true");

    await actUi(() => item("repo-b").click());
    expect(useAppStore.getState().sidebarRepoFilter).toEqual(["repo-b"]);
    expect(item("repo-b").getAttribute("aria-checked")).toBe("true");
    expect(item("view_all_projects").getAttribute("aria-checked")).toBe("false");
    expect(trigger(container, "projects").textContent).toContain("repo-b");

    await actUi(() => item("view_all_projects").click());
    expect(useAppStore.getState().sidebarRepoFilter).toBe("all");
  });

  it("toggles a filter switch into the store and counts active filters on the button", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    const { button } = await openMenu(container);
    expect(container.querySelector("[data-testid='view-filter-count']")).toBeNull();
    expect(button.getAttribute("aria-label")).toBe("filter_workspaces");

    const switches = Array.from(container.querySelectorAll<HTMLButtonElement>("[role='switch']"));
    expect(switches).toHaveLength(3);
    await actUi(() => switches[2].click());
    expect(useAppStore.getState().sidebarHideBaseBranch).toBe(true);
    await actUi(() => switches[1].click());
    expect(useAppStore.getState().sidebarHideSleeping).toBe(true);

    const badge = container.querySelector("[data-testid='view-filter-count']")!;
    expect(badge.textContent).toBe("2");
    expect(button.getAttribute("aria-label")).toBe("filter_workspaces_active:2");

    // Row display options don't count as filters.
    await actUi(() => useAppStore.setState({ sidebarShowPrTag: false, sidebarRepoFilter: ["repo-a"] }));
    expect(badge.textContent).toBe("3");
  });

  it("toggles row display, persisting running commands like the Settings row", async () => {
    const { container } = await renderUi(<WorkspaceViewMenu />);
    await openMenu(container);
    await actUi(() => trigger(container, "display").click());
    const item = (label: string) =>
      Array.from(container.querySelectorAll<HTMLElement>("[role='menuitemcheckbox']")).find(
        (el) => el.textContent === label,
      )!;

    await actUi(() => item("view_row_running_commands").click());
    expect(useAppStore.getState().showSidebarRunningCommands).toBe(true);
    expect(setAppSetting).toHaveBeenCalledWith("show_sidebar_running_commands", "true");

    await actUi(() => item("view_row_pr_tag").click());
    await actUi(() => item("view_row_branch").click());
    await actUi(() => item("view_row_turn_count").click());
    const s = useAppStore.getState();
    expect([s.sidebarShowPrTag, s.sidebarShowBranch, s.sidebarShowTurnCount]).toEqual([false, false, true]);
  });

  it("reverts running commands when saving the setting fails", async () => {
    setAppSetting.mockImplementationOnce(() => Promise.reject(new Error("disk full")));
    const { container } = await renderUi(<WorkspaceViewMenu />);
    await openMenu(container);
    await actUi(() => trigger(container, "display").click());
    const item = Array.from(container.querySelectorAll<HTMLElement>("[role='menuitemcheckbox']")).find(
      (el) => el.textContent === "view_row_running_commands",
    )!;
    await actUi(() => item.click());
    expect(useAppStore.getState().showSidebarRunningCommands).toBe(false);
  });
});
