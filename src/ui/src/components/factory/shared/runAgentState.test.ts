import { describe, expect, it } from "vitest";
import { factoryAgentState, leadAgentState, runAgentState, taskAgentState } from "./runAgentState";

describe("runAgentState", () => {
  it.each([
    ["needs_attention", "needs-you"],
    ["running", "running"],
    ["queued", "running"],
    ["completed", "done"],
    ["failed", "stopped"],
    ["stopped", "stopped"],
    ["timed_out", "stopped"],
  ] as const)("%s is %s", (status, state) => {
    expect(runAgentState({ status })).toBe(state);
  });
});

describe("taskAgentState", () => {
  it("an approval with a pending action needs you; without one it is idle", () => {
    expect(taskAgentState({ blocked: false, pending_approval_action_id: 4 }, "awaiting_approval")).toBe("needs-you");
    expect(taskAgentState({ blocked: false, pending_approval_action_id: null }, "awaiting_approval")).toBe("idle");
    expect(taskAgentState({ blocked: false }, "awaiting_approval")).toBe("idle");
  });
  it("a run that needs attention wins over blocked", () => {
    expect(taskAgentState({ blocked: true }, "in_flight", [{ status: "needs_attention" }])).toBe("needs-you");
  });
  it("blocked is stopped, backlog idle, done done", () => {
    expect(taskAgentState({ blocked: true }, "backlog")).toBe("stopped");
    expect(taskAgentState({ blocked: false }, "backlog")).toBe("idle");
    expect(taskAgentState({ blocked: false }, "done")).toBe("done");
  });
  it("a task with a running run is running", () => {
    expect(taskAgentState({ blocked: false }, "in_flight", [{ status: "running" }])).toBe("running");
  });
});

describe("leadAgentState and factoryAgentState", () => {
  it("a held lead sleeps", () => {
    expect(leadAgentState({ held: true, run: { status: "running" } })).toBe("sleeping");
    expect(leadAgentState({ run: { status: "running" } })).toBe("running");
    expect(leadAgentState({})).toBe("idle");
  });
  it("a paused factory sleeps; otherwise its runs decide", () => {
    expect(factoryAgentState("paused", [{ status: "running" }])).toBe("sleeping");
    expect(factoryAgentState("active", [{ status: "running" }, { status: "needs_attention" }])).toBe("needs-you");
    expect(factoryAgentState("active", [{ status: "running" }])).toBe("running");
    expect(factoryAgentState("active")).toBe("idle");
  });
});
