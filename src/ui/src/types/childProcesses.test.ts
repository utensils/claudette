import { describe, expect, it } from "vitest";
import {
  agentCliLabel,
  buildProcessTree,
  formatProcessAge,
  processAgeSeconds,
  type ChildProcess,
} from "./childProcesses";

function proc(pid: number, ppid: number, extra: Partial<ChildProcess> = {}): ChildProcess {
  return { pid, ppid, name: `p${pid}`, argv_summary: "", agent_cli: null, started_at_ms: pid, ...extra };
}

describe("buildProcessTree", () => {
  it("nests children under their parent, oldest first", () => {
    const rows = buildProcessTree([proc(30, 10), proc(10, 1), proc(20, 10), proc(40, 20), proc(50, 1)]);
    expect(rows.map((r) => [r.process.pid, r.depth])).toEqual([
      [10, 0], [20, 1], [40, 2], [30, 1], [50, 0],
    ]);
  });

  it("treats a process with an unknown parent as a root", () => {
    const rows = buildProcessTree([proc(7, 999), proc(8, 7)]);
    expect(rows.map((r) => [r.process.pid, r.depth])).toEqual([[7, 0], [8, 1]]);
  });

  it("shows every process once even when parents form a cycle", () => {
    const rows = buildProcessTree([proc(1, 2), proc(2, 1), proc(3, 3)]);
    expect(rows.map((r) => r.process.pid).sort()).toEqual([1, 2, 3]);
    expect(new Set(rows.map((r) => r.process.pid)).size).toBe(3);
  });

  it("orders by start time, then pid, when start times are unknown", () => {
    const rows = buildProcessTree([proc(9, 1, { started_at_ms: null }), proc(5, 1, { started_at_ms: null })]);
    expect(rows.map((r) => r.process.pid)).toEqual([5, 9]);
  });
});

describe("process age", () => {
  it("measures against the host sample time plus local elapsed time", () => {
    const p = proc(1, 0, { started_at_ms: 10_000 });
    expect(processAgeSeconds(p, { sampled_at: 70_000 }, 500, 5_500)).toBe(65);
    expect(processAgeSeconds(proc(2, 0, { started_at_ms: null }), { sampled_at: 1 }, 0, 0)).toBeNull();
    expect(processAgeSeconds(proc(3, 0, { started_at_ms: 9_000 }), { sampled_at: 1_000 }, 0, 0)).toBe(0);
  });

  it("formats compactly", () => {
    expect(formatProcessAge(42)).toBe("42s");
    expect(formatProcessAge(185)).toBe("3m");
    expect(formatProcessAge(3_900)).toBe("1h 5m");
  });
});

describe("agentCliLabel", () => {
  it("labels known agent CLIs and nothing else", () => {
    expect(agentCliLabel("cursor_agent")).toBe("Cursor Agent");
    expect(agentCliLabel("antigravity")).toBe("Antigravity");
    expect(agentCliLabel(null)).toBeNull();
    expect(agentCliLabel(undefined)).toBeNull();
  });
});
