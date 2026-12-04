// @vitest-environment happy-dom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import { ChildProcessList } from "./ChildProcessList";

vi.mock("../../hooks/useChildProcessSync", () => ({ useChildProcessSync: () => {} }));

let container: HTMLElement;

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  container = document.createElement("div");
  document.body.appendChild(container);
  useAppStore.setState({
    selectedWorkspaceId: "ws",
    selectedSessionIdByWorkspaceId: { ws: "chat" },
    workspaces: [],
    childProcesses: {},
  });
});

afterEach(() => container.remove());

function render() {
  const root = createRoot(container);
  act(() => root.render(<ChildProcessList />));
  return root;
}

describe("ChildProcessList", () => {
  it("renders nothing without processes", () => {
    const root = render();
    expect(container.textContent).toBe("");
    act(() => root.unmount());
  });

  it("lists processes nested under their parent with agent labels", () => {
    useAppStore.setState({
      childProcesses: {
        [subagentSessionKey(null, "chat")]: {
          receivedAt: Date.now(),
          snapshot: {
            chat_session_id: "chat",
            sampled_at: 100_000,
            processes: [
              { pid: 11, ppid: 10, name: "2.1.334", argv_summary: "claude -p review", agent_cli: "claude", started_at_ms: 95_000 },
              { pid: 10, ppid: 1, name: "make", argv_summary: "make review", agent_cli: null, started_at_ms: 40_000 },
            ],
          },
        },
      },
    });
    const root = render();
    const rows = [...container.querySelectorAll("section > div")].slice(1);
    expect(container.textContent).toContain("Running processes");
    expect(rows.map((row) => row.textContent)).toEqual([
      "makemake review1m",
      "Claude2.1.334claude -p review5s",
    ]);
    act(() => root.unmount());
  });
});
