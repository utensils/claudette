import { describe, expect, it } from "vitest";
import type { ToolActivity } from "../stores/useAppStore";
import type {
  ContentBlock,
  StartContentBlock,
} from "../types/agent-events";
import {
  ADVISOR_TOOL_NAME,
  applyAdvisorBlocks,
  parseAdvisorOutcome,
  serializeAdvisorResult,
  type AdvisorActivityOps,
} from "./advisorStream";

function harness() {
  const activities: ToolActivity[] = [];
  const ops: AdvisorActivityOps = {
    hasActivity: (id) => activities.some((a) => a.toolUseId === id),
    add: (activity) => activities.push(activity),
    update: (id, updates) => {
      const i = activities.findIndex((a) => a.toolUseId === id);
      if (i >= 0) activities[i] = { ...activities[i], ...updates };
    },
  };
  return { activities, ops };
}

const advisorUse: StartContentBlock = {
  type: "server_tool_use",
  id: "srvtoolu_01",
  name: "advisor",
  input: {},
};
const redactedResult: StartContentBlock = {
  type: "advisor_tool_result",
  tool_use_id: "srvtoolu_01",
  content: { type: "advisor_redacted_result" },
};

describe("applyAdvisorBlocks", () => {
  it("opens a running advisor activity, then completes it from the result block", () => {
    const { activities, ops } = harness();
    applyAdvisorBlocks([advisorUse], ops, 2);

    expect(activities).toHaveLength(1);
    expect(activities[0]).toMatchObject({
      toolUseId: "srvtoolu_01",
      toolName: ADVISOR_TOOL_NAME,
      resultText: "",
      assistantMessageOrdinal: 2,
    });
    expect(parseAdvisorOutcome(activities[0].resultText).state).toBe("consulting");

    applyAdvisorBlocks([redactedResult], ops, 2);
    expect(parseAdvisorOutcome(activities[0].resultText)).toEqual({
      state: "consulted",
      advice: null,
    });
  });

  it("is idempotent when the full assistant message repeats the streamed blocks", () => {
    const { activities, ops } = harness();
    applyAdvisorBlocks([advisorUse], ops, 0);
    applyAdvisorBlocks([redactedResult], ops, 0);
    const before = activities[0];

    const message: ContentBlock[] = [
      { type: "server_tool_use", id: "srvtoolu_01", name: "advisor" },
      redactedResult as ContentBlock,
    ];
    applyAdvisorBlocks(message, ops, 5);

    expect(activities).toHaveLength(1);
    expect(activities[0]).toEqual(before);
  });

  it("creates and completes the activity from the assistant message alone", () => {
    const { activities, ops } = harness();
    applyAdvisorBlocks(
      [
        { type: "server_tool_use", id: "srvtoolu_01", name: "advisor" },
        redactedResult as ContentBlock,
      ],
      ops,
      0,
    );
    expect(activities).toHaveLength(1);
    expect(parseAdvisorOutcome(activities[0].resultText).state).toBe("consulted");
  });

  it("ignores other server tools and results for unknown activities", () => {
    const { activities, ops } = harness();
    applyAdvisorBlocks(
      [
        { type: "server_tool_use", id: "srvtoolu_02", name: "web_search" },
        { type: "advisor_tool_result", tool_use_id: "missing", content: { type: "advisor_redacted_result" } },
        { type: "tool_use", id: "toolu_1", name: "Read" },
      ],
      ops,
      0,
    );
    expect(activities).toEqual([]);
  });
});

describe("parseAdvisorOutcome", () => {
  it("reads a missing result as in progress while live, stopped after", () => {
    expect(parseAdvisorOutcome("", true)).toEqual({ state: "consulting" });
    expect(parseAdvisorOutcome("", false)).toEqual({ state: "stopped" });
  });

  it("returns plaintext advice", () => {
    expect(
      parseAdvisorOutcome(
        serializeAdvisorResult({ type: "advisor_result", text: "  Check the parser.  " }),
      ),
    ).toEqual({ state: "consulted", advice: "Check the parser." });
  });

  it("reports the error code of a failed consultation", () => {
    expect(
      parseAdvisorOutcome(
        serializeAdvisorResult({
          type: "advisor_tool_result_error",
          error_code: "max_uses_exceeded",
        }),
      ),
    ).toEqual({ state: "failed", errorCode: "max_uses_exceeded" });
  });

  it("treats unknown or malformed results as a finished consultation", () => {
    expect(parseAdvisorOutcome(serializeAdvisorResult({ type: "Unknown" }))).toEqual({
      state: "consulted",
      advice: null,
    });
    expect(parseAdvisorOutcome("not json")).toEqual({ state: "consulted", advice: null });
  });
});
