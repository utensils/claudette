// MCP tools surface to the agent as `mcp__<server>__<tool>` (Claude / normalized
// ACP) — e.g. `mcp__datadog__search_datadog_dashboards`. Historical Antigravity
// turns persisted before normalization used single underscores (`mcp_<server>_<tool>`).
const MCP_TOOL_PATTERN = /^mcp__(.+?)__(.+)$/;
const ANTIGRAVITY_MCP_TOOL_PATTERN = /^mcp_([^_]+)_(.+)$/;

export function parseMcpToolName(
  toolName: string,
): { server: string; tool: string } | null {
  const match = MCP_TOOL_PATTERN.exec(toolName);
  if (match) return { server: match[1], tool: match[2] };
  if (!toolName.startsWith("mcp__")) {
    const agyMatch = ANTIGRAVITY_MCP_TOOL_PATTERN.exec(toolName);
    if (agyMatch) return { server: agyMatch[1], tool: agyMatch[2] };
  }
  return null;
}

export function isMcpToolName(toolName: string): boolean {
  return parseMcpToolName(toolName) !== null;
}
