import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import type { ChildProcessSnapshot } from "../../types/childProcesses";

function snap(sampled_at: number, pids: number[]): ChildProcessSnapshot {
  return {
    chat_session_id: "chat",
    sampled_at,
    processes: pids.map((pid) => ({ pid, ppid: 1, name: "sleep", argv_summary: "sleep 9", agent_cli: null, started_at_ms: 0 })),
  };
}

const key = subagentSessionKey(null, "chat");

describe("childProcessesSlice", () => {
  beforeEach(() => useAppStore.setState({ childProcesses: {} }));

  it("stores snapshots per connection and session", () => {
    useAppStore.getState().setChildProcessSnapshot(null, snap(1, [5]));
    useAppStore.getState().setChildProcessSnapshot("remote", snap(1, [6]));
    const state = useAppStore.getState().childProcesses;
    expect(state[key].snapshot.processes[0].pid).toBe(5);
    expect(state[subagentSessionKey("remote", "chat")].snapshot.processes[0].pid).toBe(6);
  });

  it("ignores an older sample, so a stale reply cannot resurrect a cleared list", () => {
    useAppStore.getState().setChildProcessSnapshot(null, snap(1, [5]));
    useAppStore.getState().setChildProcessSnapshot(null, snap(3, []));
    useAppStore.getState().setChildProcessSnapshot(null, snap(2, [5]));
    expect(useAppStore.getState().childProcesses[key].snapshot.processes).toEqual([]);
  });

  it("does not create an entry for an empty first snapshot", () => {
    useAppStore.getState().setChildProcessSnapshot(null, snap(1, []));
    expect(useAppStore.getState().childProcesses[key]).toBeUndefined();
  });
});
