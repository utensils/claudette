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
  it("counts the lines a Read returned, ignoring trailing newlines", () => {
    expect(toolCallReadLines({ toolName: "Read", resultText: "a\nb\nc\n\n" })).toBe(3);
    expect(toolCallReadLines({ toolName: "Read", resultText: "one" })).toBe(1);
  });

  it("is null for other tools and for a Read without a result", () => {
    expect(toolCallReadLines({ toolName: "Bash", resultText: "a\nb" })).toBeNull();
    expect(toolCallReadLines({ toolName: "Read", resultText: "" })).toBeNull();
    expect(toolCallReadLines({ toolName: "Read", resultText: "\n\n" })).toBeNull();
  });
});
