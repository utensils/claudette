// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../stores/useAppStore";
import type { ChatSession, Workspace } from "../types";

const reportWindowWork = vi.hoisted(() => vi.fn());
vi.mock("../services/tauri/windowWork", () => ({ reportWindowWork }));

let root: Root;
let work: typeof import("./useWindowWork");
const initial = useAppStore.getState();

const session = (id: string) => ({ id }) as ChatSession;
const reports = () => reportWindowWork.mock.calls.map(([report]) => report);
const last = () => reports().at(-1);

async function mount() {
  // A new page: nothing is reported yet.
  vi.resetModules();
  vi.doMock("../stores/useAppStore", () => ({ useAppStore }));
  work = await import("./useWindowWork");
  const Harness = () => {
    work.useWindowWork();
    return null;
  };
  root = createRoot(document.createElement("div"));
  await act(async () => root.render(<Harness />));
}

const change = (fn: () => void) => act(async () => fn());

beforeEach(() => {
  vi.useFakeTimers();
  reportWindowWork.mockReset().mockResolvedValue(undefined);
  useAppStore.setState(initial, true);
  useAppStore.setState({
    sessionsByWorkspace: { "ws-1": [session("a"), session("b")], "ws-2": [session("c")] },
  });
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.useRealTimers();
});

describe("useWindowWork", () => {
  it("reports the workspaces with queued messages, and only changes", async () => {
    await mount();
    expect(reports()).toEqual([expect.objectContaining({ queued_workspaces: [] })]);
    await change(() => useAppStore.getState().setQueuedMessage("b", "later"));
    expect(last().queued_workspaces).toEqual(["ws-1"]);
    await change(() => useAppStore.getState().setQueuedMessage("b", "and later"));
    await change(() => useAppStore.getState().setUpdateProgress(3));
    expect(reports()).toHaveLength(2);
    await change(() => useAppStore.getState().clearQueuedMessage("b"));
    expect(last().queued_workspaces).toEqual([]);
  });

  it("reports unsaved changes until they are saved or discarded", async () => {
    await mount();
    const store = useAppStore.getState();
    useAppStore.setState({ workspaces: [{ id: "ws-1", status: "Active" } as Workspace] });
    expect(last().unsaved_changes).toBe(false);
    // An editor with a Save button.
    await change(() => store.setEditorUnsaved("e", true));
    expect(last().unsaved_changes).toBe(true);
    await change(() => store.setEditorUnsaved("e", false));
    expect(last().unsaved_changes).toBe(false);
    // A file.
    const type = (text: string) =>
      change(() => {
        store.openFileTab("ws-1", "a.ts");
        store.setFileBufferContent("ws-1", "a.ts", text);
      });
    await type("x");
    expect(last().unsaved_changes).toBe(true);
    await change(() => store.setFileBufferSaved("ws-1", "a.ts", "x"));
    expect(last().unsaved_changes).toBe(false);
    await type("xy");
    expect(last().unsaved_changes).toBe(true);
    // Its workspace is gone, and the change with it.
    await change(() => store.removeWorkspace("ws-1"));
    expect(last().unsaved_changes).toBe(false);
  });

  it("sends the newest state last when it changes during a report", async () => {
    await mount();
    let arrive = () => {};
    reportWindowWork.mockImplementationOnce(() => new Promise<void>((r) => (arrive = r)));
    await change(() => useAppStore.getState().setQueuedMessage("a", "x"));
    await change(() => useAppStore.getState().clearQueuedMessage("a"));
    expect(last().queued_workspaces).toEqual(["ws-1"]);
    await change(() => arrive());
    expect(last().queued_workspaces).toEqual([]);
  });

  it("tries again after a report that failed", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    reportWindowWork.mockRejectedValueOnce(new Error("no"));
    await mount();
    expect(reports()).toHaveLength(1);
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(reports()).toHaveLength(2);
  });
});
