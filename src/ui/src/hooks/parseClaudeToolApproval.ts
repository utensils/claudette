import type { AgentApproval } from "../stores/useAppStore";

/** Added by the host to name the asking subagent; never part of the request. */
const HOST_FIELDS = new Set(["subagent_run_id"]);

function detailText(value: unknown): string {
  return typeof value === "string" ? value : JSON.stringify(value, null, 2);
}

/**
 * The approval card for a Claude Code tool request (Bash, an MCP tool, …).
 *
 * The whole input is shown, because all of it is what the user approves: the
 * command on its own row for Bash, and everything else as the tool sent it.
 * `null` for a Bash request without a command, which nobody can judge; the
 * backend refuses those itself.
 */
export function parseClaudeToolApproval(
  sessionId: string,
  toolUseId: string,
  toolName: string,
  input: Record<string, unknown>,
): AgentApproval | null {
  const base = { sessionId, toolUseId, supportsDenyReason: true, agentLabel: "Claude" };
  if (toolName === "Bash") {
    const command = typeof input.command === "string" ? input.command.trim() : "";
    if (!command) return null;
    return { ...base, kind: "commandExecution", details: [{ labelKey: "command", value: command }] };
  }
  const shown = Object.fromEntries(Object.entries(input).filter(([key]) => !HOST_FIELDS.has(key)));
  return {
    ...base,
    kind: "toolUse",
    details: [
      { labelKey: "tool", value: toolName },
      ...(Object.keys(shown).length > 0
        ? [{ labelKey: "input" as const, value: detailText(shown) }]
        : []),
    ],
  };
}
