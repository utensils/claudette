import type { AgentCli, ChildProcessNode } from "../types/childProcesses";
import { agentCliLabel } from "../types/childProcesses";
import type { ChildRun } from "../types/childRun";

const AGENT_CLIS: readonly AgentCli[] = ["claude", "codex", "antigravity", "gemini", "cursor_agent", "copilot"];

function isAgentCli(value: string): value is AgentCli {
  return (AGENT_CLIS as readonly string[]).includes(value);
}

/** Product label for a run's `harness` (an `AgentCli` in snake_case when the
 * launcher recognised the command). Unknown values are shown as sent. */
export function childRunHarnessLabel(harness: string | null): string | null {
  if (!harness) return null;
  return isAgentCli(harness) ? agentCliLabel(harness) : harness;
}

/** True when `incoming` should replace `current`, the stored row with the
 * same id. Rows only move forward: an older `updated_at` never overwrites a
 * newer one, and a finished run never goes back to `running`. */
function supersedes(current: ChildRun, incoming: ChildRun): boolean {
  if (current.status !== "running" && incoming.status === "running") return false;
  return incoming.updated_at >= current.updated_at;
}

/**
 * Merge rows (from a `child-run-updated` event or a `list_child_runs` reply)
 * into a session's runs, keyed by id, oldest first. A list reply is merged
 * too, not swapped in, so a run that arrived by event while the request was
 * in flight survives and a stale reply cannot roll a newer row back.
 * Returns `current` itself when nothing changed.
 */
export function mergeChildRuns(current: readonly ChildRun[], incoming: readonly ChildRun[]): readonly ChildRun[] {
  let next: ChildRun[] | null = null;
  for (const run of incoming) {
    const rows: readonly ChildRun[] = next ?? current;
    const index = rows.findIndex((row) => row.id === run.id);
    if (index !== -1 && !supersedes(rows[index], run)) continue;
    next ??= [...current];
    if (index === -1) next.push(run);
    else next[index] = run;
  }
  if (!next) return current;
  return next.sort((a, b) => (a.started_at < b.started_at ? -1 : a.started_at > b.started_at ? 1 : 0));
}

/**
 * Running runs by launcher pid. Only running runs label a process row: the
 * pid is display-only and can be reused once a run has finished.
 */
export function runningChildRunsByPid(runs: readonly ChildRun[]): Map<number, ChildRun> {
  const byPid = new Map<number, ChildRun>();
  for (const run of runs) if (run.status === "running") byPid.set(run.pid, run);
  return byPid;
}

/** The label a run is shown under: its `--name`, else its command. */
export function childRunLabel(run: ChildRun): string {
  return run.name?.trim() || run.command;
}

/**
 * Seconds a run has taken: until now while it runs, until `finished_at`
 * once it has ended. Null when a timestamp does not parse.
 */
export function childRunElapsedSeconds(run: ChildRun, nowMs: number): number | null {
  const start = Date.parse(run.started_at);
  const end = run.status === "running" || !run.finished_at ? nowMs : Date.parse(run.finished_at);
  if (Number.isNaN(start) || Number.isNaN(end)) return null;
  return Math.max(0, Math.floor((end - start) / 1000));
}

export interface FocusedProcessRows {
  rows: ChildProcessNode[];
  hiddenCount: number;
}

/**
 * Collapse the process list to what matters for nested agents: agent CLIs,
 * launcher processes of running child runs, everything nested under those,
 * and every ancestor of them (so the script that started an agent stays
 * visible). Long-lived helpers such as MCP servers drop out. When nothing
 * qualifies, every row is kept: there is nothing to make stand out.
 * `nodes` must be in `buildProcessTree` order.
 */
export function focusProcessRows(
  nodes: readonly ChildProcessNode[],
  runPids: ReadonlySet<number>,
): FocusedProcessRows {
  const byPid = new Map(nodes.map((node) => [node.process.pid, node.process]));
  const keep = new Set<number>();
  for (const { process } of nodes) {
    if (!process.agent_cli && !runPids.has(process.pid)) continue;
    // Ancestors (cycle-safe: stop at a pid already kept).
    let current: typeof process | undefined = process;
    while (current && !keep.has(current.pid)) {
      keep.add(current.pid);
      current = current.ppid === current.pid ? undefined : byPid.get(current.ppid);
    }
  }
  if (keep.size === 0) return { rows: [...nodes], hiddenCount: 0 };
  // Descendants: in tree order a subtree directly follows its root, at a
  // greater depth.
  let subtreeDepth: number | null = null;
  const rows: ChildProcessNode[] = [];
  for (const node of nodes) {
    if (subtreeDepth !== null && node.depth <= subtreeDepth) subtreeDepth = null;
    const anchor = Boolean(node.process.agent_cli) || runPids.has(node.process.pid);
    if (anchor && subtreeDepth === null) subtreeDepth = node.depth;
    if (subtreeDepth !== null || keep.has(node.process.pid)) rows.push(node);
  }
  return { rows, hiddenCount: nodes.length - rows.length };
}
