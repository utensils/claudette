// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  deleteWorkspace: vi.fn(),
  loadDiffFiles: vi.fn(),
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, opts?: Record<string, unknown>) =>
      opts ? `${key}${JSON.stringify(opts)}` : key,
  }),
  Trans: ({ i18nKey }: { i18nKey: string }) => i18nKey,
  initReactI18next: { type: "3rdParty", init: () => {} },
}));

vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../stores/useAppStore";
import { makeWorkspace } from "../sidebar/sidebarTreeFixtures";
import { DeleteWorkspaceModal } from "./DeleteWorkspaceModal";

let root: Root;
let container: HTMLElement;

describe("DeleteWorkspaceModal", () => {
  beforeEach(() => {
    document.body.innerHTML = "";
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    mocks.deleteWorkspace.mockReset();
    mocks.loadDiffFiles.mockReset();
    useAppStore.setState({
      activeModal: "deleteWorkspace",
      modalData: { wsId: "ws-1", wsName: "sidekick-xml", checkLoss: false },
      workspaces: [makeWorkspace("ws-1", { name: "sidekick-xml" })],
      selectedWorkspaceId: "ws-1",
      toasts: [],
    });
  });

  afterEach(async () => {
    await act(async () => root.unmount());
    container.remove();
  });

  function confirmButton(): HTMLButtonElement {
    const btn = [...document.querySelectorAll<HTMLButtonElement>("button")].find(
      (el) => el.textContent === "delete_workspace_confirm",
    );
    if (!btn) throw new Error("delete confirm button not found");
    return btn;
  }

  it("says that a kept worktree stays on disk, for an archived workspace only", async () => {
    await act(async () => root.render(<DeleteWorkspaceModal />));
    expect(document.body.textContent).toContain("delete_workspace_kept_note");

    mocks.loadDiffFiles.mockReturnValue(new Promise(() => {}));
    useAppStore.setState({ modalData: { wsId: "ws-1", wsName: "sidekick-xml", checkLoss: true } });
    await act(async () => root.render(<DeleteWorkspaceModal />));
    expect(document.body.textContent).not.toContain("delete_workspace_kept_note");
  });

  it("closes immediately on confirm without waiting for deleteWorkspace to finish", async () => {
    let resolveDelete!: () => void;
    mocks.deleteWorkspace.mockReturnValue(
      new Promise<void>((resolve) => {
        resolveDelete = resolve;
      }),
    );

    await act(async () => {
      root.render(<DeleteWorkspaceModal />);
    });

    await act(async () => {
      confirmButton().click();
    });

    // Modal closes right away so the user is never blocked while deletion runs.
    expect(useAppStore.getState().activeModal).toBeNull();
    expect(mocks.deleteWorkspace).toHaveBeenCalledWith("ws-1");

    // Once the backend commit resolves, the workspace is removed from the store.
    await act(async () => {
      resolveDelete();
      await Promise.resolve();
    });
    expect(useAppStore.getState().workspaces).toEqual([]);
    expect(useAppStore.getState().selectedWorkspaceId).toBeNull();
  });

  it("shows a toast and keeps the workspace intact when the backend refuses deletion", async () => {
    const errorSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    mocks.deleteWorkspace.mockRejectedValue(
      'this is the lead workspace of factory "Ship", which is active',
    );

    try {
      await act(async () => {
        root.render(<DeleteWorkspaceModal />);
      });

      await act(async () => {
        confirmButton().click();
      });
      await act(async () => {
        await Promise.resolve();
      });

      expect(useAppStore.getState().activeModal).toBeNull();
      expect(useAppStore.getState().workspaces.map((w) => w.id)).toEqual(["ws-1"]);
      const messages = useAppStore.getState().toasts.map((t) => t.message);
      expect(messages).toHaveLength(1);
      expect(messages[0]).toContain("delete_workspace_failed");
      expect(messages[0]).toContain('factory \\"Ship\\"');
    } finally {
      errorSpy.mockRestore();
    }
  });
});
