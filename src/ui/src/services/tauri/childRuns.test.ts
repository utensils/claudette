import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invoke = vi.fn();
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invoke(...args),
}));

import { listChildRuns, requestChildRunStop } from "./childRuns";
import { setRemoteRoutingResolver } from "./remoteRouting";

describe("child run service", () => {
  beforeEach(() => invoke.mockReset());
  afterEach(() =>
    setRemoteRoutingResolver({
      connectionForWorkspace: () => null,
      connectionForSession: () => null,
    }),
  );

  it("lists local child runs by session id", async () => {
    invoke.mockResolvedValue([]);
    await listChildRuns("s1", null);
    expect(invoke).toHaveBeenCalledWith("list_child_runs", { sessionId: "s1" });
  });

  it("lists a remote session's runs from its paired host", async () => {
    invoke.mockResolvedValue([]);
    await listChildRuns("s1", "conn-1");
    expect(invoke).toHaveBeenCalledWith("send_remote_command", {
      connectionId: "conn-1",
      method: "list_child_runs",
      params: { chat_session_id: "s1" },
    });
    expect(invoke).not.toHaveBeenCalledWith("list_child_runs", expect.anything());
  });

  it("requests a local stop by run id", async () => {
    invoke.mockResolvedValue(undefined);
    await requestChildRunStop("r1", "s1");
    expect(invoke).toHaveBeenCalledWith("request_child_run_stop", { id: "r1" });
  });

  it("requests a remote stop from the host that owns the chat, naming the chat", async () => {
    setRemoteRoutingResolver({
      connectionForWorkspace: () => null,
      connectionForSession: (id) => (id === "s1" ? "conn-1" : null),
    });
    invoke.mockResolvedValue(null);
    await requestChildRunStop("r1", "s1");
    expect(invoke).toHaveBeenCalledWith("send_remote_command", {
      connectionId: "conn-1",
      method: "request_child_run_stop",
      params: { chat_session_id: "s1", id: "r1" },
    });
    expect(invoke).not.toHaveBeenCalledWith("request_child_run_stop", expect.anything());
  });
});
