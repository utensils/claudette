import { describe, expect, it } from "vitest";
import { buildProcessTree, type ChildProcess } from "../types/childProcesses";
import type { ChildRun } from "../types/childRun";
import {
  CHILD_RUN_STATUS_STATE,
  childRunElapsedSeconds,
  childRunMeta,
  childRunHarnessLabel,
  childRunLabel,
  focusProcessRows,
  mergeChildRuns,
  processRowView,
  runningChildRunsByPid,
} from "./childRuns";

function makeRun(overrides: Partial<ChildRun> = {}): ChildRun {
  return {
    id: "r1",
    session_id: "chat",
    name: "claude review",
    command: "claude -p 'Review the diff'",
    harness: "claude",
    pid: 4242,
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

function proc(pid: number, ppid: number, name: string, extra: Partial<ChildProcess> = {}): ChildProcess {
  return { pid, ppid, name, argv_summary: name, agent_cli: null, started_at_ms: pid, ...extra };
}

describe("mergeChildRuns", () => {
  it("adds new runs and keeps them oldest first", () => {
    const late = makeRun({ id: "b", started_at: "2026-12-02T10:05:00.000000Z" });
    const early = makeRun({ id: "a", started_at: "2026-12-02T10:01:00.000000Z" });
    expect(mergeChildRuns([late], [early]).map((r) => r.id)).toEqual(["a", "b"]);
  });

  it("replaces a row with a newer update", () => {
    const current = [makeRun()];
    const next = mergeChildRuns(current, [makeRun({ summary: "2 findings", updated_at: "2026-12-02T10:01:00.000000Z" })]);
    expect(next[0].summary).toBe("2 findings");
  });

  it("ignores an older row, so a stale list reply cannot roll an event back", () => {
    const current = [makeRun({ summary: "new", updated_at: "2026-12-02T10:02:00.000000Z" })];
    const next = mergeChildRuns(current, [makeRun({ summary: "old", updated_at: "2026-12-02T10:01:00.000000Z" })]);
    expect(next).toBe(current);
  });

  it("never moves a finished run back to running", () => {
    const current = [makeRun({ status: "completed", exit_code: 0, updated_at: "2026-12-02T10:01:00.000000Z" })];
    const next = mergeChildRuns(current, [makeRun({ status: "running", updated_at: "2026-12-02T10:01:00.000000Z" })]);
    expect(next).toBe(current);
  });

  it("keeps a run that arrived by event when a list reply omits it", () => {
    const fromEvent = makeRun({ id: "new" });
    const next = mergeChildRuns([fromEvent], [makeRun({ id: "old", started_at: "2026-12-02T09:00:00.000000Z" })]);
    expect(next.map((r) => r.id)).toEqual(["old", "new"]);
  });

  it("returns the same array when nothing changed", () => {
    const current = [makeRun()];
    expect(mergeChildRuns(current, [])).toBe(current);
  });
});

describe("runningChildRunsByPid", () => {
  it("maps only running runs, since a finished run's pid can be reused", () => {
    const byPid = runningChildRunsByPid([
      makeRun({ id: "done", pid: 7, status: "completed" }),
      makeRun({ id: "live", pid: 8 }),
      makeRun({ id: "lost", pid: 9, status: "lost" }),
    ]);
    expect([...byPid.keys()]).toEqual([8]);
    expect(byPid.get(8)?.id).toBe("live");
  });
});

describe("labels and elapsed time", () => {
  it("labels a run by its name, else its command", () => {
    expect(childRunLabel(makeRun())).toBe("claude review");
    expect(childRunLabel(makeRun({ name: null }))).toBe("claude -p 'Review the diff'");
    expect(childRunLabel(makeRun({ name: "  " }))).toBe("claude -p 'Review the diff'");
  });

  it("names known harnesses and shows unknown ones as sent", () => {
    expect(childRunHarnessLabel("cursor_agent")).toBe("Cursor Agent");
    expect(childRunHarnessLabel("something_new")).toBe("something_new");
    expect(childRunHarnessLabel(null)).toBeNull();
  });

  it("measures a running run until now and a finished run until it finished", () => {
    const start = Date.parse("2026-12-02T10:00:00Z");
    expect(childRunElapsedSeconds(makeRun(), start + 65_500)).toBe(65);
    const finished = makeRun({ status: "failed", finished_at: "2026-12-02T10:00:30.000000Z" });
    expect(childRunElapsedSeconds(finished, start + 999_000)).toBe(30);
  });

  it("returns null for an unparsable timestamp", () => {
    expect(childRunElapsedSeconds(makeRun({ started_at: "nope" }), Date.now())).toBeNull();
  });
});

describe("focusProcessRows", () => {
  const tree = buildProcessTree([
    proc(10, 1, "node mcp-server"),
    proc(20, 1, "zsh"),
    proc(21, 20, "make"),
    proc(22, 21, "claudette"),
    proc(23, 22, "claude", { agent_cli: "claude" }),
    proc(24, 23, "rg"),
    proc(30, 1, "sleep"),
  ]);
  const names = (rows: { process: ChildProcess }[]) => rows.map((r) => r.process.name);

  it("keeps agents with their ancestors and descendants and hides other processes", () => {
    const { rows, hiddenCount } = focusProcessRows(tree, new Set());
    expect(names(rows)).toEqual(["zsh", "make", "claudette", "claude", "rg"]);
    expect(hiddenCount).toBe(2);
  });

  it("keeps launcher processes of running runs and what they started", () => {
    const plain = buildProcessTree([proc(10, 1, "node mcp-server"), proc(22, 1, "claudette"), proc(25, 22, "sleep")]);
    const { rows, hiddenCount } = focusProcessRows(plain, new Set([22]));
    expect(names(rows)).toEqual(["claudette", "sleep"]);
    expect(hiddenCount).toBe(1);
  });

  it("keeps everything when there is no agent to make stand out", () => {
    const plain = buildProcessTree([proc(10, 1, "node mcp-server"), proc(30, 1, "cargo")]);
    expect(focusProcessRows(plain, new Set())).toEqual({ rows: plain, hiddenCount: 0 });
  });

  it("survives a parent cycle", () => {
    const cyclic = buildProcessTree([proc(5, 6, "a", { agent_cli: "codex" }), proc(6, 5, "b")]);
    expect(focusProcessRows(cyclic, new Set()).rows).toHaveLength(2);
  });
});

describe("CHILD_RUN_STATUS_STATE", () => {
  it("maps each run status to an AgentStatus glyph", () => {
    expect(CHILD_RUN_STATUS_STATE).toEqual({
      running: "running",
      completed: "done",
      failed: "stopped",
      stopped: "stopped",
      // Over and not resumable, like a disconnected sub-agent.
      lost: "stopped",
    });
  });
});

describe("childRunMeta", () => {
  const now = Date.parse("2026-12-02T10:01:04.000Z");

  it("counts a running run up to now, with its harness and no exit code", () => {
    expect(childRunMeta(makeRun({ exit_code: 3 }), now)).toEqual({ elapsed: "1m", exitCode: null, harness: "Claude" });
  });

  it("stops the clock at finished_at and shows the exit code once ended", () => {
    const done = makeRun({ status: "completed", exit_code: 0, finished_at: "2026-12-02T10:00:42.000Z" });
    expect(childRunMeta(done, now)).toEqual({ elapsed: "42s", exitCode: 0, harness: "Claude" });
  });

  it("leaves out what is unknown", () => {
    const lost = makeRun({ status: "lost", harness: null, started_at: "garbage" });
    expect(childRunMeta(lost, now)).toEqual({ elapsed: null, exitCode: null, harness: null });
  });
});

describe("processRowView", () => {
  it("shows the command line first and the process name in the meta", () => {
    const view = processRowView({ process: proc(10, 1, "zsh", { argv_summary: "zsh -c ./review.sh" }), depth: 1 }, undefined);
    expect(view).toEqual({ pid: 10, depth: 1, command: "zsh -c ./review.sh", agent: null, name: "zsh", run: null, isAgent: false });
  });

  it("falls back to the name without a command line (remote hosts strip it)", () => {
    const view = processRowView({ process: proc(10, 1, "cargo", { argv_summary: undefined }), depth: 0 }, undefined);
    expect(view.command).toBe("cargo");
    expect(view.name).toBeNull();
  });

  it("marks agent CLIs and labels a run launcher by its run", () => {
    expect(processRowView({ process: proc(23, 22, "codex", { agent_cli: "codex" }), depth: 2 }, undefined)).toMatchObject({
      agent: "Codex",
      isAgent: true,
    });
    const run = makeRun({ pid: 22 });
    expect(processRowView({ process: proc(22, 1, "claudette", { argv_summary: "claudette agent run" }), depth: 0 }, run)).toMatchObject({
      command: "claude review",
      name: "claudette",
      run,
      isAgent: true,
    });
  });
});
