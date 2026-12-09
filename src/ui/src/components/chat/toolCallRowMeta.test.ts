import { describe, expect, it } from "vitest";
import { toolCallReadLines, toolCallRowStatus } from "./toolCallRowMeta";

describe("toolCallRowStatus", () => {
  it("is done for completed turns regardless of result", () => {
    expect(toolCallRowStatus({ resultText: "" }, false)).toBe("done");
  });

  it("is running in the live turn until the result lands", () => {
    expect(toolCallRowStatus({ resultText: "" }, true)).toBe("running");
    expect(toolCallRowStatus({ resultText: "ok" }, true)).toBe("done");
  });
});

describe("toolCallReadLines", () => {
  it("counts the numbered lines a Read returned", () => {
    const text = "     1→a\n     2→b\n     3→c\n";
    expect(toolCallReadLines({ toolName: "Read", resultText: text })).toBe(3);
    expect(toolCallReadLines({ toolName: "Read", resultText: "1\tone" })).toBe(1);
    expect(toolCallReadLines({ toolName: "Read", resultText: "1: first\n2: second\n" })).toBe(2);
  });

  it("ignores reminders and notes appended to the output", () => {
    const text = "     1→a\n     2→b\n\n<system-reminder>\nnote\n</system-reminder>";
    expect(toolCallReadLines({ toolName: "Read", resultText: text })).toBe(2);
  });

  it("is null for other tools, a missing result, or unnumbered output", () => {
    expect(toolCallReadLines({ toolName: "Bash", resultText: "1→a" })).toBeNull();
    expect(toolCallReadLines({ toolName: "Read", resultText: "" })).toBeNull();
    expect(toolCallReadLines({ toolName: "Read", resultText: "File does not exist." })).toBeNull();
  });
});
