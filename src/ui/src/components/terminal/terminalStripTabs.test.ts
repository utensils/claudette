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
  it("shows PTY tabs and hides an unrevealed Claudette terminal", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2), makeTab(3)];
    expect(stripTerminalTabs(tabs, [], true).map((t) => t.id)).toEqual([2, 3]);
  });

  it("shows a revealed Claudette terminal in its stored position", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2)];
    expect(stripTerminalTabs(tabs, [1], true).map((t) => t.id)).toEqual([1, 2]);
  });

  it("hides a revealed Claudette terminal while the setting is off", () => {
    const tabs = [makeTab(1, "agent_task"), makeTab(2)];
    expect(stripTerminalTabs(tabs, [1], false).map((t) => t.id)).toEqual([2]);
  });

  it("returns nothing for a workspace with no tabs loaded", () => {
    expect(stripTerminalTabs(undefined, [1], true)).toEqual([]);
  });
});
