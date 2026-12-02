import { beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invoke(...args),
}));

import { listChildRuns, requestChildRunStop } from "./childRuns";

describe("child run service", () => {
  beforeEach(() => invoke.mockReset());

  it("lists local child runs by session id", async () => {
    invoke.mockResolvedValue([]);
    await listChildRuns("s1", null);
    expect(invoke).toHaveBeenCalledWith("list_child_runs", { sessionId: "s1" });
  });

  it("returns no runs for a remote session without calling the host", async () => {
    expect(await listChildRuns("s1", "conn-1")).toEqual([]);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("requests a stop by run id", async () => {
    invoke.mockResolvedValue(undefined);
    await requestChildRunStop("r1");
    expect(invoke).toHaveBeenCalledWith("request_child_run_stop", { id: "r1" });
  });
});
