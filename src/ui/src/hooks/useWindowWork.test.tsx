// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../stores/useAppStore";
import type { ChatSession } from "../types";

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
