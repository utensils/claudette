// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type HandlerRecord = (event: { payload: unknown }) => void;
const registeredHandlers = new Map<string, HandlerRecord[]>();

vi.mock("@tauri-apps/api/event", () => ({
  listen: (eventName: string, handler: HandlerRecord) => {
    const list = registeredHandlers.get(eventName) ?? [];
    list.push(handler);
    registeredHandlers.set(eventName, list);
    return Promise.resolve(() => {
      const after = registeredHandlers.get(eventName)?.filter((h) => h !== handler) ?? [];
      registeredHandlers.set(eventName, after);
    });
  },
}));

import {
  useWorkspaceScmLinkSync,
  WORKSPACE_SCM_LINK_UPDATED_EVENT,
} from "./useWorkspaceScmLinkSync";
import { useAppStore } from "../stores/useAppStore";
import type { WorkspaceScmLink } from "../types/plugin";

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function mountHook(): Promise<void> {
  function Probe() {
    useWorkspaceScmLinkSync();
    return null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<Probe />);
  });
}

const link: WorkspaceScmLink = {
  workspace_id: "w",
  repo_id: "r",
  kind: "pr",
  number: 7,
  url: "u",
  title: "t",
  created_at: "2026-12-22",
  purpose: "review",
  reviewed_sha: null,
  reviewed_at: null,
};

beforeEach(() => {
  registeredHandlers.clear();
  useAppStore.setState({ workspaceScmLinks: {}, selectedWorkspaceId: "other" });
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
});

describe("useWorkspaceScmLinkSync", () => {
  it("stores each link the backend writes and leaves the selection alone", async () => {
    await mountHook();
    const [handler] =
      registeredHandlers.get(WORKSPACE_SCM_LINK_UPDATED_EVENT) ?? [];
    act(() => handler({ payload: link }));
    expect(useAppStore.getState().workspaceScmLinks.w).toEqual(link);

    const reviewed = { ...link, reviewed_sha: "abc", reviewed_at: "now" };
    act(() => handler({ payload: reviewed }));
    expect(useAppStore.getState().workspaceScmLinks.w).toEqual(reviewed);
    expect(useAppStore.getState().selectedWorkspaceId).toBe("other");
  });
});
