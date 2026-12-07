// @vitest-environment happy-dom

import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const requestChildRunStop = vi.fn();
vi.mock("../../services/tauri/childRuns", () => ({
  listChildRuns: () => Promise.resolve([]),
  requestChildRunStop: (...args: unknown[]) => requestChildRunStop(...args),
}));
vi.mock("../../hooks/useChildRunSync", () => ({ useChildRunSync: () => {} }));
vi.mock("../../hooks/useChildProcessSync", () => ({ useChildProcessSync: () => {} }));

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { subagentSessionKey } from "../../types/subagent";
import type { ChildRun } from "../../types/childRun";
import { ChildRunList } from "./ChildRunList";
import { ChildProcessList } from "./ChildProcessList";

let container: HTMLElement;
const key = subagentSessionKey(null, "chat");

function makeRun(overrides: Partial<ChildRun> = {}): ChildRun {
  return {
    id: "r1",
    session_id: "chat",
    name: "codex review",
    command: "codex exec review",
    harness: "codex",
    pid: 22,
    status: "running",
    exit_code: null,
    summary: "3 findings",
    log_path: "/data/child-runs/r1.log",
    started_at: new Date(Date.now() - 90_000).toISOString(),
    updated_at: new Date().toISOString(),
    finished_at: null,
    stop_requested: false,
    ...overrides,
  };
}

beforeEach(() => {
  (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
  requestChildRunStop.mockReset();
  container = document.createElement("div");
  document.body.appendChild(container);
  useAppStore.setState({
    selectedWorkspaceId: "ws",
    selectedSessionIdByWorkspaceId: { ws: "chat" },
    workspaces: [],
    childProcesses: {},
    childRuns: {},
  });
});

afterEach(() => container.remove());

function render(node: React.ReactNode) {
  const root = createRoot(container);
  act(() => root.render(node));
  return root;
}

const stopButtons = () => [...container.querySelectorAll<HTMLButtonElement>("button[aria-label^='Stop ']")];
/** Each process row's body (command line, then meta), without the age column. */
const rowTexts = () => [...container.querySelectorAll("section li")].map((r) => r.children[1]?.textContent);

describe("ChildRunList", () => {
  it("renders nothing without runs", () => {
    const root = render(<ChildRunList />);
    expect(container.textContent).toBe("");
    act(() => root.unmount());
  });

  it("shows each run as a sub-agent row: glyph, name, summary, status word and mono meta", () => {
    useAppStore.setState({
      childRuns: {
        [key]: [
          makeRun(),
          makeRun({
            id: "r2",
            name: null,
            command: "make test",
            harness: null,
            status: "failed",
            exit_code: 2,
            summary: null,
            log_path: "/data/child-runs/r2.log",
            // 70s after the default start (90s ago): clear of the 1m boundary.
            finished_at: new Date(Date.now() - 20_000).toISOString(),
          }),
        ],
      },
    });
    const root = render(<ChildRunList />);
    expect(container.querySelector("h3")?.textContent).toBe("Launched agents2");
    const rows = [...container.querySelectorAll("section li")];
    expect(rows).toHaveLength(2);
    expect(rows[0].querySelector("[data-state]")?.getAttribute("data-state")).toBe("running");
    expect(rows[0].textContent).toBe("codex review3 findingsRunning · 1m · Codex/data/child-runs/r1.log");
    expect(rows[1].querySelector("[data-state]")?.getAttribute("data-state")).toBe("stopped");
    expect(rows[1].textContent).toBe("make testFailed · 1m · exit 2/data/child-runs/r2.log");
    act(() => root.unmount());
  });

  it("offers Stop as an icon-only ghost button only while the run is live", () => {
    useAppStore.setState({ childRuns: { [key]: [makeRun(), makeRun({ id: "r2", name: "done one", status: "completed", exit_code: 0 })] } });
    const root = render(<ChildRunList />);
    const stops = stopButtons();
    expect(stops).toHaveLength(1);
    expect(stops[0].getAttribute("aria-label")).toBe("Stop codex review");
    expect(stops[0].dataset.variant).toBe("ghost");
    expect(stops[0].textContent).toBe("");
    expect(stops[0].querySelector('[data-icon="stop"]')).not.toBeNull();
    expect(stops[0].disabled).toBe(false);
    act(() => root.unmount());
  });

  it("requests a stop by run id and shows Stopping once requested", async () => {
    requestChildRunStop.mockResolvedValue(undefined);
    useAppStore.setState({ childRuns: { [key]: [makeRun()] } });
    const root = render(<ChildRunList />);
    await act(async () => stopButtons()[0]?.click());
    expect(requestChildRunStop).toHaveBeenCalledWith("r1", "chat");
    act(() => useAppStore.getState().mergeChildRunRows(null, [makeRun({ stop_requested: true, updated_at: new Date(Date.now() + 1000).toISOString() })]));
    expect(stopButtons()[0]?.disabled).toBe(true);
    expect(stopButtons()[0]?.title).toBe("Stopping…");
    expect(container.querySelector("section li")?.textContent).toContain("Stopping…");
    act(() => root.unmount());
  });

  it("shows a remote run without a log path and stops it through its chat", async () => {
    requestChildRunStop.mockResolvedValue(null);
    const { log_path: _omitted, ...remote } = makeRun({ command: "codex" });
    useAppStore.setState({
      workspaces: [{ id: "ws", remote_connection_id: "conn-1" } as never],
      childRuns: { [subagentSessionKey("conn-1", "chat")]: [remote] },
    });
    const root = render(<ChildRunList />);
    const text = container.textContent ?? "";
    expect(text).toContain("codex review");
    expect(text).not.toContain("child-runs");
    expect(container.querySelector('[aria-label="Copy log path"]')).toBeNull();
    await act(async () => stopButtons()[0]?.click());
    expect(requestChildRunStop).toHaveBeenCalledWith("r1", "chat");
    act(() => root.unmount());
  });

  it("keeps the log path copyable through an icon button", () => {
    useAppStore.setState({ childRuns: { [key]: [makeRun()] } });
    const root = render(<ChildRunList />);
    const copy = container.querySelector<HTMLButtonElement>('[aria-label="Copy log path"]');
    expect(copy?.querySelector('[data-icon="copy"]')).not.toBeNull();
    act(() => root.unmount());
  });

  it("says Lost with a hint for a run whose launcher vanished", () => {
    useAppStore.setState({ childRuns: { [key]: [makeRun({ status: "lost" })] } });
    const root = render(<ChildRunList />);
    const word = [...container.querySelectorAll("span")].find((s) => s.textContent === "Lost");
    expect(word?.title).toBe("The launcher exited without reporting how the run ended");
    expect(stopButtons()).toHaveLength(0);
    act(() => root.unmount());
  });

  it("shows a rejected stop request", async () => {
    requestChildRunStop.mockRejectedValue("Unknown child run");
    useAppStore.setState({ childRuns: { [key]: [makeRun()] } });
    const root = render(<ChildRunList />);
    await act(async () => stopButtons()[0]?.click());
    expect(container.querySelector("[role=alert]")?.textContent).toContain("Unknown child run");
    act(() => root.unmount());
  });
});

describe("ChildProcessList with child runs", () => {
  function setProcesses() {
    useAppStore.setState({
      childProcesses: {
        [key]: {
          receivedAt: Date.now(),
          snapshot: {
            chat_session_id: "chat",
            sampled_at: 100_000,
            processes: [
              { pid: 10, ppid: 1, name: "node", argv_summary: "node mcp-server.js", agent_cli: null, started_at_ms: 1_000 },
              { pid: 20, ppid: 1, name: "zsh", argv_summary: "zsh -c ./review.sh", agent_cli: null, started_at_ms: 50_000 },
              { pid: 22, ppid: 20, name: "claudette", argv_summary: "claudette agent run --name codex review -- codex exec", agent_cli: null, started_at_ms: 60_000 },
              { pid: 23, ppid: 22, name: "codex", argv_summary: "codex exec review", agent_cli: "codex", started_at_ms: 61_000 },
            ],
          },
        },
      },
    });
  }

  it("shows a running run's name on its launcher row and collapses other processes", () => {
    setProcesses();
    useAppStore.setState({ childRuns: { [key]: [makeRun()] } });
    const root = render(<ChildProcessList />);
    expect(rowTexts()).toEqual([
      "zsh -c ./review.shzsh · PID 20",
      "codex reviewRun · claudette · PID 22",
      "codex exec reviewCodex · codex · PID 23",
    ]);
    const toggle = [...container.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.startsWith("Show all"));
    expect(toggle?.textContent).toBe("Show all processes (1 more)");
    expect(toggle?.dataset.variant).toBe("ghost");
    act(() => toggle?.click());
    expect(container.querySelectorAll("section li")).toHaveLength(4);
    expect(container.textContent).toContain("Show agents only");
    act(() => root.unmount());
  });

  it("does not label a row from a finished run whose pid may be reused", () => {
    setProcesses();
    useAppStore.setState({ childRuns: { [key]: [makeRun({ status: "completed", exit_code: 0 })] } });
    const root = render(<ChildProcessList />);
    const launcher = [...container.querySelectorAll("section li")].find((r) => r.textContent?.includes("PID 22"));
    expect(launcher?.textContent?.startsWith("claudette agent run")).toBe(true);
    expect(launcher?.textContent).not.toContain("Run ·");
    act(() => root.unmount());
  });
});
