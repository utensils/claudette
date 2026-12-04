import { beforeEach, describe, expect, it, vi } from "vitest";

const listChildRuns = vi.fn();
vi.mock("../../services/tauri/childRuns", () => ({
  listChildRuns: (...args: unknown[]) => listChildRuns(...args),
}));

import { useAppStore } from "../useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import type { ChildRun } from "../../types/childRun";

function makeRun(overrides: Partial<ChildRun> = {}): ChildRun {
  return {
    id: "r1",
    session_id: "chat",
    name: null,
    command: "sleep 20",
    harness: null,
    pid: 99,
    status: "running",
    exit_code: null,
    summary: null,
    log_path: "/data/child-runs/r1.log",
    started_at: "2026-12-02T10:00:00.000000Z",
    updated_at: "2026-12-02T10:00:00.000000Z",
    finished_at: null,
    stop_requested: false,
    ...overrides,
  };
}

const key = subagentSessionKey(null, "chat");

describe("childRunsSlice", () => {
  beforeEach(() => {
    listChildRuns.mockReset();
    useAppStore.setState({ childRuns: {} });
  });

  it("files event rows under their chat", () => {
    useAppStore.getState().mergeChildRunRows(null, [makeRun(), makeRun({ id: "r2", session_id: "other" })]);
    const state = useAppStore.getState().childRuns;
    expect(state[key].map((r) => r.id)).toEqual(["r1"]);
    expect(state[subagentSessionKey(null, "other")].map((r) => r.id)).toEqual(["r2"]);
  });

  it("a list reply that started before a finish event does not reopen the run", async () => {
    let resolve: (runs: ChildRun[]) => void = () => {};
    listChildRuns.mockReturnValue(new Promise<ChildRun[]>((r) => (resolve = r)));
    const reload = useAppStore.getState().reloadChildRuns(null, "chat");
    useAppStore.getState().mergeChildRunRows(null, [
      makeRun({ status: "completed", exit_code: 0, updated_at: "2026-12-02T10:01:00.000000Z" }),
    ]);
    resolve([makeRun()]);
    await reload;
    expect(useAppStore.getState().childRuns[key][0].status).toBe("completed");
  });

  it("keeps state unchanged when the host has no such command", async () => {
    listChildRuns.mockRejectedValue(new Error("unknown command"));
    const before = useAppStore.getState().childRuns;
    await useAppStore.getState().reloadChildRuns(null, "chat");
    expect(useAppStore.getState().childRuns).toBe(before);
  });
});
