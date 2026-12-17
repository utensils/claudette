import { describe, expect, it } from "vitest";
import { holdsTerminalsClosedForRunWake } from "./terminalRunWake";

const base = { id: "w1", woken_for_run_at: null, remote_connection_id: null };
const woken = { ...base, woken_for_run_at: "2026-12-17T10:00:00Z" };

describe("holdsTerminalsClosedForRunWake", () => {
  it("holds a run-woken workspace the user has not opened", () => {
    expect(holdsTerminalsClosedForRunWake(woken, "other", false)).toBe(true);
    expect(holdsTerminalsClosedForRunWake(woken, null, false)).toBe(true);
  });

  it("releases it once it is the selected workspace", () => {
    expect(holdsTerminalsClosedForRunWake(woken, "w1", false)).toBe(false);
  });

  it("keeps shells the user already opened when they switch away", () => {
    expect(holdsTerminalsClosedForRunWake(woken, "other", true)).toBe(false);
  });

  it("never holds an ordinary awake workspace", () => {
    expect(holdsTerminalsClosedForRunWake(base, "other", false)).toBe(false);
    expect(
      holdsTerminalsClosedForRunWake({ id: "w1", remote_connection_id: null }, "other", false),
    ).toBe(false);
  });

  it("ignores remote rows and unknown workspaces", () => {
    expect(
      holdsTerminalsClosedForRunWake({ ...woken, remote_connection_id: "r1" }, "other", false),
    ).toBe(false);
    expect(holdsTerminalsClosedForRunWake(undefined, "other", false)).toBe(false);
  });
});
