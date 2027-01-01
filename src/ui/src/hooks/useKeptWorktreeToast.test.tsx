// @vitest-environment happy-dom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";

const events = vi.hoisted(() => ({ handlers: new Map<string, (event: { payload: unknown }) => void>() }));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: (event: { payload: unknown }) => void) => {
    events.handlers.set(name, handler);
    return () => events.handlers.delete(name);
  }),
}));

import { useAppStore } from "../stores/useAppStore";
import { useKeptWorktreeToast } from "./useKeptWorktreeToast";

function Probe() {
  useKeptWorktreeToast();
  return null;
}

it("says where the files are when an archive kept a worktree", async () => {
  useAppStore.setState({ toasts: [] });
  const root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Probe />));

  const left = { path: "/wt/feature", why: "uncommitted_files", detail: null, restorable: true };
  const payload = { workspace_id: "w1", workspace_name: "feature", left };
  act(() => events.handlers.get("workspace-worktree-left")?.({ payload }));

  const [toast] = useAppStore.getState().toasts;
  expect(toast.message).toContain("feature");
  expect(toast.message).toContain("/wt/feature");

  await act(async () => root.unmount());
  expect(events.handlers.size).toBe(0);
});
