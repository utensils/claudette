// Test-only: document tool calls in the shape each harness leaves in a
// `ToolActivity` (what is persisted and replayed on reopen).
//
// DERIVED, NOT RECORDED. No harness CLI was signed in when these were
// written, so every shape below is derived from Claudette's own mapping code,
// with the bodies PR 1106 captured from the MCP tools' test run:
//
// - Claude Code: src/ui/src/hooks/useAgentStream.ts:1259 stores
//   `JSON.stringify(block.content)` of the CLI's `tool_result`, i.e. the MCP
//   content array (a string content is stored as is).
// - Codex: src/agent/codex_app_server.rs:3244 names the tool
//   `mcp__<server>__<tool>`; codex_item_result_content (:3262) sends the item's
//   `result` (assumed `{content, structuredContent}`, the MCP result), else its
//   `error` (assumed `{message}`), else `{"status": …}`; useAgentStream
//   stringifies it.
// - Antigravity (ACP): src/agent/acp/tools.rs normalises `mcp_claudette_<tool>`
//   to `mcp__claudette__<tool>` (older rows kept the single-underscore name);
//   src/agent/acp/mod.rs:1675 sends extract_acp_tool_output
//   (src/agent/acp/protocol.rs:697), the text blocks joined with "\n", or ""
//   when there is none, as a plain string.
//
// RECORDED: drop real recordings into `RECORDED` below (one entry per
// harness: tool name, input JSON and result text copied from a real
// `ToolActivity`); `recordedActivities()` turns them into activities so
// tests can run them beside the derived shapes.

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
      // An MCP result with `isError: true` still carries its content.
      return JSON.stringify({ content, structuredContent: null, ...(isError ? { isError } : {}) });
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

/** A tool call copied from a real harness session. */
export interface RecordedCall {
  harness: Harness;
  /** What the call is: "doc_create ok", "doc_edit conflict", … */
  label: string;
  toolName: string;
  inputJson: string;
  resultText: string;
}

/** Real recordings, added by whoever records them in the dev app. Empty
 *  until then: nothing here was recorded. */
export const RECORDED: RecordedCall[] = [];

export function recordedActivities(): Array<{ call: RecordedCall; activity: ToolActivity }> {
  return RECORDED.map((call, index) => ({
    call,
    activity: {
      toolUseId: `recorded-${index}`,
      toolName: call.toolName,
      inputJson: call.inputJson,
      resultText: call.resultText,
      collapsed: true,
      summary: "",
    },
  }));
}
