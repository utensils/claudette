/** Agent CLIs the host recognises (`claudette::process_tree::AgentCli`). */
export type AgentCli =
  | "claude"
  | "codex"
  | "antigravity"
  | "gemini"
  | "cursor_agent"
  | "copilot";

/** One descendant of a chat's agent process. Paired remote hosts strip
 * `argv_summary`, so it is optional here. */
export interface ChildProcess {
  pid: number;
  ppid: number;
  name: string;
  argv_summary?: string;
  agent_cli?: AgentCli | null;
  started_at_ms?: number | null;
}

/** Payload of the `chat-child-processes` event and `list_chat_child_processes`. */
export interface ChildProcessSnapshot {
  chat_session_id: string;
  /** Host clock, ms since the Unix epoch. */
  sampled_at: number;
  processes: ChildProcess[];
}

export interface ChildProcessNode {
  process: ChildProcess;
  depth: number;
}

const AGENT_CLI_LABELS: Record<AgentCli, string> = {
  claude: "Claude",
  codex: "Codex",
  antigravity: "Antigravity",
  gemini: "Gemini",
  cursor_agent: "Cursor Agent",
  copilot: "Copilot",
};

/** Product name for an agent CLI (not translated: these are brand names). */
export function agentCliLabel(cli: AgentCli | null | undefined): string | null {
  return cli ? (AGENT_CLI_LABELS[cli] ?? null) : null;
}

function byStart(a: ChildProcess, b: ChildProcess) {
  return (a.started_at_ms ?? 0) - (b.started_at_ms ?? 0) || a.pid - b.pid;
}

/**
 * Flatten processes into display order: each process followed by its
 * children (oldest first), with its nesting depth. A process whose parent
 * is not in the list is a root (a direct child of the agent). Every process
 * appears exactly once, even if the parent links form a cycle.
 */
export function buildProcessTree(processes: readonly ChildProcess[]): ChildProcessNode[] {
  const pids = new Set(processes.map((p) => p.pid));
  const children = new Map<number, ChildProcess[]>();
  const roots: ChildProcess[] = [];
  for (const process of processes) {
    if (process.ppid !== process.pid && pids.has(process.ppid)) {
      const siblings = children.get(process.ppid) ?? [];
      siblings.push(process);
      children.set(process.ppid, siblings);
    } else {
      roots.push(process);
    }
  }
  const out: ChildProcessNode[] = [];
  const seen = new Set<number>();
  const visit = (process: ChildProcess, depth: number) => {
    if (seen.has(process.pid)) return;
    seen.add(process.pid);
    out.push({ process, depth });
    for (const child of [...(children.get(process.pid) ?? [])].sort(byStart)) visit(child, depth + 1);
  };
  for (const root of [...roots].sort(byStart)) visit(root, 0);
  // Processes only reachable through a parent cycle have no root; show
  // them flat rather than dropping them.
  for (const process of [...processes].sort(byStart)) visit(process, 0);
  return out;
}

/**
 * How long a process has been running, in seconds, as of `nowMs` on this
 * machine. Measured against the host's `sampled_at` so a remote host's
 * clock skew does not matter; `receivedAtMs` is when this machine got the
 * snapshot. Null when the start time is unknown.
 */
export function processAgeSeconds(
  process: ChildProcess,
  snapshot: Pick<ChildProcessSnapshot, "sampled_at">,
  receivedAtMs: number,
  nowMs: number,
): number | null {
  if (process.started_at_ms == null) return null;
  const ageAtSample = snapshot.sampled_at - process.started_at_ms;
  return Math.max(0, Math.floor((ageAtSample + Math.max(0, nowMs - receivedAtMs)) / 1000));
}

/** Compact age: "42s", "3m", "1h 5m". */
export function formatProcessAge(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  return `${Math.floor(minutes / 60)}h ${minutes % 60}m`;
}
