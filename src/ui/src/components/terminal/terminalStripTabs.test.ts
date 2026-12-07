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
  // Rows the old bottom panel auto-created ("Terminal 1" in every
  // workspace) and the backend's Claudette terminal stay out of the strip
  // until something opens them.
  it("shows only tabs that were opened into the strip", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2), makeTab(3)];
    expect(stripTerminalTabs(tabs, [], true)).toEqual([]);
    expect(stripTerminalTabs(tabs, [3], true).map((t) => t.id)).toEqual([3]);
  });

  it("keeps opened tabs in their stored order", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2)];
    expect(stripTerminalTabs(tabs, [2, 1], true).map((t) => t.id)).toEqual([1, 2]);
  });

  it("hides an opened Claudette terminal while the setting is off", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2)];
    expect(stripTerminalTabs(tabs, [1, 2], false).map((t) => t.id)).toEqual([2]);
  });

  it("returns nothing for a workspace with no tabs loaded", () => {
    expect(stripTerminalTabs(undefined, [1], true)).toEqual([]);
  });
});
