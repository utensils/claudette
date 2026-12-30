// @vitest-environment happy-dom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { focusSubagentControl } from "./focusSubagentControl";

describe("focusSubagentControl", () => {
  beforeEach(() => {
    Element.prototype.scrollIntoView = vi.fn();
    document.body.innerHTML =
      '<div tabindex="-1" data-subagent-control="run-a"></div><div tabindex="-1" data-subagent-control="toolu_b"></div>';
  });

  it("focuses the card of the run, by run id or launching tool call", () => {
    expect(focusSubagentControl(["run-b", "toolu_b"])).toBe(true);
    expect(document.activeElement?.getAttribute("data-subagent-control")).toBe("toolu_b");
  });

  it("reports when the agent has no card", () => {
    expect(focusSubagentControl(["other", undefined, null])).toBe(false);
  });
});
