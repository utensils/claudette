import { describe, expect, it } from "vitest";
import { holdsTerminalsClosedForRunWake, noteRunWakeOpen } from "./terminalRunWake";

const base = { id: "w1", woken_for_run_at: null, remote_connection_id: null };
const woken = { ...base, woken_for_run_at: "2026-12-17T10:00:00Z" };
const none = new Map<string, string>();

describe("holdsTerminalsClosedForRunWake", () => {
  it("holds a run-woken workspace the user has not opened", () => {
    expect(holdsTerminalsClosedForRunWake(woken, "other", none)).toBe(true);
    expect(holdsTerminalsClosedForRunWake(woken, null, none)).toBe(true);
  });

  it("releases it while it is the selected workspace", () => {
    expect(holdsTerminalsClosedForRunWake(woken, "w1", none)).toBe(false);
  });

  it("keeps released once opened for this marker, but not for a new one", () => {
    const opens = new Map([["w1", woken.woken_for_run_at]]);
    expect(holdsTerminalsClosedForRunWake(woken, "other", opens)).toBe(false);
    const next = { ...woken, woken_for_run_at: "2026-12-18T10:00:00Z" };
    expect(holdsTerminalsClosedForRunWake(next, "other", opens)).toBe(true);
  });

  it("never holds an ordinary awake workspace", () => {
    expect(holdsTerminalsClosedForRunWake(base, "other", none)).toBe(false);
    expect(
      holdsTerminalsClosedForRunWake({ id: "w1", remote_connection_id: null }, "other", none),
    ).toBe(false);
  });

  it("ignores remote rows and unknown workspaces", () => {
    expect(
      holdsTerminalsClosedForRunWake({ ...woken, remote_connection_id: "r1" }, "other", none),
    ).toBe(false);
    expect(holdsTerminalsClosedForRunWake(undefined, "other", none)).toBe(false);
  });
});

describe("noteRunWakeOpen", () => {
  it("records a selection or a queued terminal command, nothing else", () => {
    const opens = new Map<string, string>();
    noteRunWakeOpen(opens, woken, "other", false);
    expect(opens.size).toBe(0);
    noteRunWakeOpen(opens, woken, "w1", false);
    expect(opens.get("w1")).toBe(woken.woken_for_run_at);
    const viaCommand = new Map<string, string>();
    noteRunWakeOpen(viaCommand, woken, "other", true);
    expect(viaCommand.get("w1")).toBe(woken.woken_for_run_at);
  });

  it("ignores workspaces without a marker and remote rows", () => {
    const opens = new Map<string, string>();
    noteRunWakeOpen(opens, base, "w1", true);
    noteRunWakeOpen(opens, { ...woken, remote_connection_id: "r1" }, "w1", true);
    expect(opens.size).toBe(0);
  });
});
