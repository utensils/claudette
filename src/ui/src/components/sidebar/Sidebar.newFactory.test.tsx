// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Repository } from "../../types";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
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

describe("Sidebar repository menu: New factory", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    useAppStore.setState({
      repositories: [repo],
      workspaces: [],
      sidebarGroupBy: "project",
      sidebarRepoFilter: "all",
      repoCollapsed: {},
      activeModal: null,
      modalData: {},
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  it("opens the create-factory modal for that repository", async () => {
    await act(async () => {
      root.render(<Sidebar />);
    });
    const header = container.querySelector<HTMLElement>('[class*="repoHeader"]')!;
    await act(async () => {
      header.dispatchEvent(
        new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 5, clientY: 5 }),
      );
    });

    const labels = [...document.querySelectorAll('[role="menuitem"]')].map((el) => el.textContent);
    expect(labels).toContain("create.menu");
    // The existing item is still there, next to the new one.
    expect(labels).toContain("context_discover_worktrees");

    const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find(
      (el) => el.textContent === "create.menu",
    )!;
    await act(async () => {
      item.click();
    });

    expect(useAppStore.getState().activeModal).toBe("createFactory");
    expect(useAppStore.getState().modalData).toEqual({ repoId: "repo-1" });
  });
});
