// Test-only: document tool calls as each harness records them in a
// `ToolActivity`. Bodies are the ones PR 1106 captured from a test run of the
// MCP tools; the wrappings follow each harness's mapping code:
//
// - Claude Code: `useAgentStream` stores `JSON.stringify(block.content)` of
//   the CLI's `tool_result`, i.e. the MCP content array.
// - Codex: `codex_item_result_content` (src/agent/codex_app_server.rs) sends
//   the app server item's `result` (`{content, structuredContent}`) or its
//   `error` (`{message}`), which `useAgentStream` stringifies.
// - Antigravity: `extract_acp_tool_output` (src/agent/acp/protocol.rs) joins
//   the text blocks with "\n". Rows written before ACP names were normalised
//   kept `mcp_claudette_<tool>`.
//
// None of these was recorded from a signed-in harness CLI.

import type { ToolActivity } from "../../../stores/useAppStore";

export type Harness = "claude_code" | "codex" | "antigravity";
export const HARNESSES: Harness[] = ["claude_code", "codex", "antigravity"];

export const DOC_ID = "0b7d4c2e-9f1a-4e7b-8c3d-5a6f7e8d9c01";
export const OTHER_DOC_ID = "1c8e5d3f-0a2b-4f8c-9d4e-6b7a8f9e0d12";

export function toolName(harness: Harness, tool: string, legacyAcp = false): string {
  return harness === "antigravity" && legacyAcp ? `mcp_claudette_${tool}` : `mcp__claudette__${tool}`;
}

/** The result text a harness stores for an MCP result with these blocks. */
export function wrapResult(harness: Harness, blocks: string[], isError = false): string {
  const content = blocks.map((text) => ({ type: "text", text }));
  switch (harness) {
    case "claude_code":
      return JSON.stringify(content);
    case "codex":
      return isError
        ? JSON.stringify({ message: blocks[0] })
        : JSON.stringify({ content, structuredContent: null });
    case "antigravity":
      return blocks.join("\n");
  }
}

export function createdBody(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    diff_from_previous: null,
    id: DOC_ID,
    message: "Saved version 1. Use base_version 1 for your next doc_edit or doc_replace.",
    title: "Checkout got slower in 2.4",
    url: `claudette-doc://${DOC_ID}/v1`,
    version: 1,
    warnings: [],
    ...overrides,
  });
}

export function editedBody(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    diff_from_previous: { added: 6, removed: 1 },
    id: DOC_ID,
    message: "Saved version 2. Use base_version 2 for your next doc_edit or doc_replace.",
    title: "Checkout got slower in 2.4",
    url: `claudette-doc://${DOC_ID}/v2`,
    version: 2,
    warnings: [],
    ...overrides,
  });
}

export function conflictBody(base: number, current: number): string {
  return JSON.stringify({
    base_version: base,
    changes_since: [],
    current_version: current,
    diff: { added: 1, removed: 1 },
    diff_summary: "+1 −1",
    error: "version_conflict",
    hint: `Call doc_get to read version ${current}, check your change still applies, then retry with base_version ${current}.`,
    message: `The document moved on from version ${base} to ${current}; nothing was saved.`,
  });
}

export const CREATE_HTML =
  '<!doctype html><html><head><script src="https://cdn.jsdelivr.net/npm/chart.js@4.4.0/dist/chart.umd.min.js"></script></head><body><h1>Checkout</h1></body></html>';

export function createInput(overrides: Record<string, unknown> = {}): string {
  return JSON.stringify({
    title: "Checkout got slower in 2.4",
    description: "Address lookups explain the p95 jump.",
    html: CREATE_HTML,
    ...overrides,
  });
}

export function editInput(base = 1): string {
  return JSON.stringify({
    id: DOC_ID,
    base_version: base,
    edits: [{ old_string: "p95", new_string: "p95 and p99" }],
    change_summary: "Add p99 to the latency toggle",
  });
}

let nextId = 0;

export function docActivity(
  harness: Harness,
  tool: string,
  inputJson: string,
  resultText: string,
  options: { legacyAcp?: boolean; toolUseId?: string } = {},
): ToolActivity {
  nextId += 1;
  return {
    toolUseId: options.toolUseId ?? `${harness}-${tool}-${nextId}`,
    toolName: toolName(harness, tool, options.legacyAcp),
    inputJson,
    resultText,
    collapsed: true,
    summary: "",
  };
}
