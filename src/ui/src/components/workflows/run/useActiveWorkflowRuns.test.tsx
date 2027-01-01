// @vitest-environment happy-dom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listActiveWorkflowRuns: vi.fn(),
  onWorkflowRunUpdated: vi.fn(),
}));

vi.mock("../../../services/tauri/workflowRuns", () => mocks);

import { useAppStore } from "../../../stores/useAppStore";
import { FIRST_READ_RETRY_MS, loadActiveWorkflowRuns, useActiveWorkflowRuns } from "./useActiveWorkflowRuns";

const ids = () => useAppStore.getState().activeWorkflowRuns.map((r) => r.id);
const tick = () => new Promise((r) => setTimeout(r, 0));

describe("the list of workflows at work", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useAppStore.setState({ activeWorkflowRuns: [] });
  });

  it("reads again after a change that came during a read, and ends with that", async () => {
    let first!: (runs: unknown) => void;
    mocks.listActiveWorkflowRuns
      .mockReturnValueOnce(new Promise((r) => (first = r)))
      .mockResolvedValue([{ id: "newer" }]);
    const reading = loadActiveWorkflowRuns();
    void loadActiveWorkflowRuns();
    void loadActiveWorkflowRuns();
    expect(mocks.listActiveWorkflowRuns).toHaveBeenCalledTimes(1);
    first([{ id: "older" }]);
    await reading;
    expect(mocks.listActiveWorkflowRuns).toHaveBeenCalledTimes(2);
    expect(ids()).toEqual(["newer"]);
  });

  it("stops offering to send words for a run that asks nothing any more", async () => {
    useAppStore.setState({ workflowComments: {}, unsavedEditors: [] });
    useAppStore.getState().setWorkflowComment("q1", "run-1", "Smaller steps");
    useAppStore.getState().setWorkflowComment("q2", "run-2", "Keep this");
    mocks.listActiveWorkflowRuns.mockResolvedValue([{ id: "run-2", status: "needs_owner" }]);
    await loadActiveWorkflowRuns();
    const { workflowComments, unsavedEditors } = useAppStore.getState();
    expect(workflowComments).toMatchObject({ q1: { closed: true }, q2: { text: "Keep this" } });
    expect(workflowComments.q2.closed).toBeUndefined();
    expect(unsavedEditors).toContain("workflow-answer");
  });

  it("reads again when the first read fails, and not after it is gone", async () => {
    vi.useFakeTimers();
    try {
      mocks.onWorkflowRunUpdated.mockResolvedValue(() => {});
      mocks.listActiveWorkflowRuns.mockRejectedValueOnce(new Error("busy")).mockResolvedValue([{ id: "late" }]);
      function Probe() {
        useActiveWorkflowRuns();
        return null;
      }
      const root = createRoot(document.createElement("div"));
      await act(async () => root.render(<Probe />));
      await act(async () => vi.advanceTimersByTimeAsync(FIRST_READ_RETRY_MS[0]));
      expect(ids()).toEqual(["late"]);
      await act(async () => root.unmount());

      // It goes while a read is on its way, which then fails.
      let fail!: (err: Error) => void;
      mocks.listActiveWorkflowRuns
        .mockReset()
        .mockReturnValue(new Promise((_, reject) => (fail = reject)));
      const again = createRoot(document.createElement("div"));
      await act(async () => again.render(<Probe />));
      await act(async () => vi.advanceTimersByTimeAsync(0));
      await act(async () => again.unmount());
      fail(new Error("busy"));
      await vi.advanceTimersByTimeAsync(60_000);
      expect(mocks.listActiveWorkflowRuns).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("stops listening when the window's layout goes", async () => {
    const stop = vi.fn();
    mocks.onWorkflowRunUpdated.mockResolvedValue(stop);
    mocks.listActiveWorkflowRuns.mockResolvedValue([]);
    function Probe() {
      useActiveWorkflowRuns();
      return null;
    }
    const root = createRoot(document.createElement("div"));
    await act(async () => root.render(<Probe />));
    await act(async () => tick());
    expect(stop).not.toHaveBeenCalled();
    await act(async () => root.unmount());
    await tick();
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
