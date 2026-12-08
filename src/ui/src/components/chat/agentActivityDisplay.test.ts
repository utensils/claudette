import { describe, expect, it } from "vitest";
import type { ToolActivity } from "../../stores/useAppStore";
import {
  agentResultText,
  isBackgroundAgentLaunch,
  agentSubagentType,
  agentTaskState,
  withHostAgentStatus,
} from "./agentActivityDisplay";

function agent(overrides: Partial<ToolActivity> = {}): ToolActivity {
  return {
    toolUseId: "a1",
    toolName: "Agent",
    inputJson: JSON.stringify({ description: "Spike", subagent_type: "Explore", model: "haiku" }),
    resultText: "",
    collapsed: true,
    summary: "",
    ...overrides,
  };
}

describe("agentTaskState with model attribution and silence fields", () => {
  const attributed = {
    agentModel: "claude-haiku-5-5",
    agentModelSource: "input",
    agentContextWindow: 200_000,
    agentLastEventAt: "2026-01-01T00:00:00Z",
  };

  it("is unaffected by model fields and a long silence", () => {
    expect(agentTaskState(agent({ ...attributed, agentStatus: "running" }))).toBe("progress");
    expect(agentTaskState(agent({ ...attributed, agentStatus: "completed" }))).toBe("done");
    expect(agentTaskState(agent({ ...attributed, agentStatus: "failed" }))).toBe("error");
    expect(agentTaskState(agent({ ...attributed, agentStatus: "stopped" }))).toBe("stopped");
  });

  it("still infers done from a result and progress from a live turn", () => {
    expect(agentTaskState(agent({ ...attributed, agentResultText: "ok" }))).toBe("done");
    expect(agentTaskState(agent(attributed), true)).toBe("progress");
    expect(agentTaskState(agent(attributed), false)).toBe("queued");
  });

  it("reads the subagent type from the input", () => {
    expect(agentSubagentType(agent())).toBe("Explore");
  });
});

describe("a background launch's acknowledgement", () => {
  const launched = (overrides: Partial<ToolActivity> = {}) =>
    agent({
      inputJson: JSON.stringify({ description: "Walk", run_in_background: true }),
      resultText: '[{"text":"Async agent launched successfully."}]',
      ...overrides,
    });

  it("is not the agent's result", () => {
    expect(agentResultText(launched())).toBe("");
    expect(agentResultText(launched({ agentResultText: "Found 3 tables" }))).toBe("Found 3 tables");
  });

  it("does not make an agent with no status look done", () => {
    expect(agentTaskState(launched(), true)).toBe("progress");
    expect(agentTaskState(launched(), false)).toBe("queued");
    expect(agentTaskState(launched({ agentStatus: "completed" }))).toBe("done");
  });

  it("is recognised when the CLI backgrounded the agent on its own", () => {
    const auto = agent({
      inputJson: JSON.stringify({ description: "Walk" }),
      resultText: '[{"type":"text","text":"Async agent launched successfully. (internal metadata)"}]',
    });
    expect(isBackgroundAgentLaunch(auto)).toBe(true);
    expect(agentResultText(auto)).toBe("");
    expect(isBackgroundAgentLaunch(agent({ resultText: "Async agent launched successfully." }))).toBe(true);
    expect(isBackgroundAgentLaunch(agent({ resultText: "ok" }))).toBe(false);
  });

  it("still counts a foreground agent's tool result", () => {
    expect(agentResultText(agent({ resultText: "ok" }))).toBe("ok");
  });
});

describe("withHostAgentStatus", () => {
  it("ends a running activity the host marked disconnected", () => {
    const orphan = agent({ agentStatus: "running" });
    expect(agentTaskState(withHostAgentStatus(orphan, "disconnected"))).toBe("stopped");
  });

  it("takes a terminal host status over a stale running one", () => {
    expect(withHostAgentStatus(agent({ agentStatus: "running" }), "completed").agentStatus).toBe("completed");
  });

  it("leaves live and already-finished activities alone", () => {
    const live = agent({ agentStatus: "running" });
    expect(withHostAgentStatus(live, "running")).toBe(live);
    expect(withHostAgentStatus(live, null)).toBe(live);
    const done = agent({ agentStatus: "completed" });
    expect(withHostAgentStatus(done, "disconnected")).toBe(done);
  });
});
