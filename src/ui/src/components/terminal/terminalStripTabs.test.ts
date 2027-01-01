import { describe, expect, it } from "vitest";
import type { TerminalTab } from "../../types";
import { stripTerminalTabs } from "./terminalStripTabs";

function makeTab(id: number, kind: TerminalTab["kind"] = "pty"): TerminalTab {
  return {
    id,
    workspace_id: "ws-1",
    title: kind === "agent_task" ? "Claudette terminal" : `Terminal ${id}`,
    kind,
    is_script_output: false,
    sort_order: id,
    created_at: "2026-12-06T00:00:00Z",
  };
}

describe("stripTerminalTabs", () => {
  it("shows only tabs that were opened into the strip", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2), makeTab(3)];
    expect(stripTerminalTabs(tabs, [])).toEqual([]);
    expect(stripTerminalTabs(tabs, [3]).map((t) => t.id)).toEqual([3]);
  });

  it("keeps opened tabs in their stored order", () => {
    const tabs = [makeTab(1), makeTab(2)];
    expect(stripTerminalTabs(tabs, [2, 1]).map((t) => t.id)).toEqual([1, 2]);
  });

  it("ignores a legacy read-only tab even if previously revealed", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2)];
    expect(stripTerminalTabs(tabs, [1, 2]).map((t) => t.id)).toEqual([2]);
  });

  it("returns nothing for a workspace with no tabs loaded", () => {
    expect(stripTerminalTabs(undefined, [1])).toEqual([]);
  });
});
