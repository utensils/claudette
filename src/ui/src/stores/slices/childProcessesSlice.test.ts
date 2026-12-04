import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import { processAgeSeconds, type ChildProcessSnapshot } from "../../types/childProcesses";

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

  it("a re-fetched unchanged list does not make processes younger", () => {
    const store = useAppStore.getState();
    store.setChildProcessSnapshot(null, snap(60_000, [5]));
    const first = useAppStore.getState().childProcesses[key];
    const before = processAgeSeconds(first.snapshot.processes[0], first.snapshot, first.receivedAt, first.receivedAt + 30_000);
    // The host stamps the read time on list_chat_child_processes replies.
    store.setChildProcessSnapshot(null, snap(90_000, [5]));
    const second = useAppStore.getState().childProcesses[key];
    const after = processAgeSeconds(second.snapshot.processes[0], second.snapshot, second.receivedAt, second.receivedAt);
    expect(after).toBeGreaterThanOrEqual(before ?? Infinity);
  });
});
