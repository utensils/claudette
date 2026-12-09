// Test-only: document tool calls in the shape each harness leaves in a
// `ToolActivity` (what is persisted and replayed on reopen).
//
// Claude Code and Antigravity are RECORDED (see `RECORDED` below; 2026-12-09,
// dev build of feat/documents). Codex is still DERIVED: its account hit a usage
// limit, so it could not be recorded. The derived shapes below come from
// Claudette's own mapping code, with the bodies PR 1106 captured from the MCP
// tools' test run:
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
// What the recordings showed beyond the derivation: Claude Code stores a
// success as a JSON content-block array but a version-conflict error as the bare
// JSON object; Antigravity adds a `toolSummary` key to the input, stores bare
// result strings, and replaces a long doc_guide result with a "The tool's output
// was truncated" notice. `recordedActivities()` turns `RECORDED` into activities
// so tests can run them beside the derived shapes.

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

/** Real recordings, copied from `ToolActivity` rows of a live dev app: per
 *  harness, doc_guide, doc_create (v1), doc_edit (v1 to v2) and a doc_edit
 *  with a stale base_version (version conflict). Local paths are scrubbed; the
 *  doc_guide results are truncated (marked in the text); the doc_create `html`
 *  was shortened to a small valid document, everything else is verbatim. */
// The shortened html is a stand-in: the later doc_edit inputs still target the
// original (unshortened) document text, so the recordings are not
// self-consistent as a document. The card model never reads document text
// beyond its size and script hosts, so that does not matter here.
export const RECORDED_HTML = "<!doctype html><html><head><title>UAT</title></head><body><h1>UAT</h1></body></html>";
export const RECORDED: RecordedCall[] = [
  {
    harness: "claude_code",
    label: "doc_guide",
    toolName: "mcp__claudette__doc_guide",
    inputJson: "",
    resultText: "[{\"text\":\"{\\\"cdn_allowlist\\\":[\\\"cdn.jsdelivr.net\\\",\\\"cdnjs.cloudflare.com\\\",\\\"unpkg.com\\\"],\\\"guide_markdown\\\":\\\"(in content block 2, verbatim)\\\",\\\"theme_css\\\":\\\"(in content block 3, verbatim)\\\",\\\"warnings\\\":[]}\",\"type\":\"text\"},{\"text\":\"# Writing a Claudette document\\n\\nA document is one self-contained HTML file that you save with the `doc_*` tools. Claudette shows it as a card in the chat and opens it in a pane beside the conversation. Call `doc_guide` once per session; it returns this guide, the theme stylesheet (`theme_css`) and the CDN allowlist. You do not need to call it again.\\n\\n## Tool…(truncated by lead)",
  },
  {
    harness: "claude_code",
    label: "doc_create ok",
    toolName: "mcp__claudette__doc_create",
    inputJson: "{\"title\": \"UAT Claude Code\", \"description\": \"Small test document for UAT of the Claudette Documents tools.\", \"tags\": [\"uat\", \"test\"], \"html\": \"<!doctype html><html><head><title>UAT</title></head><body><h1>UAT</h1></body></html>\"}",
    resultText: "[{\"text\":\"{\\\"diff_from_previous\\\":null,\\\"id\\\":\\\"1145a5a7-8cca-4ffb-b084-ff2425cdbad0\\\",\\\"message\\\":\\\"Saved version 1. Use base_version 1 for your next doc_edit or doc_replace.\\\",\\\"title\\\":\\\"UAT Claude Code\\\",\\\"url\\\":\\\"claudette-doc://1145a5a7-8cca-4ffb-b084-ff2425cdbad0/v1\\\",\\\"version\\\":1,\\\"warnings\\\":[]}\",\"type\":\"text\"}]",
  },
  {
    harness: "claude_code",
    label: "doc_edit ok",
    toolName: "mcp__claudette__doc_edit",
    inputJson: "{\"id\": \"1145a5a7-8cca-4ffb-b084-ff2425cdbad0\", \"base_version\": 1, \"edits\": [{\"old_string\":\"<h1>UAT Claude Code</h1>\",\"new_string\":\"<h1>UAT Claude Code (edited heading)</h1>\"}], \"change_summary\": \"Changed the heading text for the UAT edit test.\"}",
    resultText: "[{\"text\":\"{\\\"diff_from_previous\\\":{\\\"added\\\":1,\\\"removed\\\":1},\\\"id\\\":\\\"1145a5a7-8cca-4ffb-b084-ff2425cdbad0\\\",\\\"message\\\":\\\"Saved version 2. Use base_version 2 for your next doc_edit or doc_replace.\\\",\\\"title\\\":\\\"UAT Claude Code\\\",\\\"url\\\":\\\"claudette-doc://1145a5a7-8cca-4ffb-b084-ff2425cdbad0/v2\\\",\\\"version\\\":2,\\\"warnings\\\":[]}\",\"type\":\"text\"}]",
  },
  {
    harness: "claude_code",
    label: "doc_edit conflict",
    toolName: "mcp__claudette__doc_edit",
    inputJson: "{\"id\": \"1145a5a7-8cca-4ffb-b084-ff2425cdbad0\", \"base_version\": 1, \"edits\": [{\"old_string\": \"<p>This is the first paragraph of the UAT test document.</p>\", \"new_string\": \"<p>This first paragraph was changed using a stale base_version.</p>\"}], \"change_summary\": \"Stale-version test: changed the first paragraph.\"}",
    resultText: "{\"base_version\":1,\"changes_since\":[{\"author\":{\"chat_message_id\":\"bf89d96b-f4d8-4609-b132-fc3357b09cc7\",\"chat_session_id\":\"80ab504f-adb4-4a78-881f-9846b57b4b81\",\"harness\":\"claude_code\",\"repository_id\":\"a0077ab0-f889-4619-903d-f7b2d00fa061\",\"repository_name\":\"repo\",\"workspace_id\":\"09d57a56-d4e0-48ef-ab72-b21080e52cb6\",\"workspace_name\":\"test-docs-create-htm\"},\"change_summary\":\"Changed the heading text for the UAT edit test.\",\"created_at\":\"2026-12-09T19:33:27.127654Z\",\"number\":2,\"source\":\"mcp\"}],\"current_version\":2,\"diff\":{\"added\":1,\"removed\":1},\"diff_summary\":\"+1 −1\",\"error\":\"version_conflict\",\"hint\":\"Call doc_get to read version 2, check your change still applies, then retry with base_version 2.\",\"message\":\"The document moved on from version 1 to 2; nothing was saved.\"}",
  },
  {
    harness: "antigravity",
    label: "doc_guide",
    toolName: "mcp__claudette__doc_guide",
    inputJson: "{\"toolSummary\":\"Read Claudette document guide\"}",
    resultText: "The tool's output was truncated due to being too long. You can find the full output in a file at file:///Users/example/.gemini/antigravity-cli/brain/6eda085f-e869-48fe-97ec-48984a13d5eb/.system_generated/steps/3/output.txt.\n\nHere is a preview with the middle of the output truncated:\n{\"cdn_allowlist\":[\"cdn.jsdelivr.net\",\"cdnjs.cloudflare.com\",\"unpkg.com\"],\"guide_markdown\":\"(in content block 2, verbatim)\",\"theme_css\":\"(in content block 3, verbatim)\",\"warnings\":[]}\n# Writing a Claudette document\n\nA document is one self-contained HTML file that you save with the `doc_*` tools. Claudette shows it a…(truncated by lead)",
  },
  {
    harness: "antigravity",
    label: "doc_create ok",
    toolName: "mcp__claudette__doc_create",
    inputJson: "{\"description\":\"A small test document for verifying Claudette Documents create and edit behavior.\",\"html\":\"<!doctype html><html><head><title>UAT</title></head><body><h1>UAT</h1></body></html>\",\"tags\":[\"uat\",\"test\"],\"title\":\"UAT Antigravity\",\"toolSummary\":\"Create UAT Antigravity document\"}",
    resultText: "{\"diff_from_previous\":null,\"id\":\"9eb932b3-5133-4b4f-bce6-7289d23197a9\",\"message\":\"Saved version 1. Use base_version 1 for your next doc_edit or doc_replace.\",\"title\":\"UAT Antigravity\",\"url\":\"claudette-doc://9eb932b3-5133-4b4f-bce6-7289d23197a9/v1\",\"version\":1,\"warnings\":[]}",
  },
  {
    harness: "antigravity",
    label: "doc_edit ok",
    toolName: "mcp__claudette__doc_edit",
    inputJson: "{\"base_version\":1,\"change_summary\":\"Updated the heading text for UAT verification.\",\"edits\":[{\"new_string\":\"<h1>UAT Antigravity — Revised</h1>\",\"old_string\":\"<h1>UAT Antigravity</h1>\"}],\"id\":\"9eb932b3-5133-4b4f-bce6-7289d23197a9\",\"toolSummary\":\"Edit document heading text\"}",
    resultText: "{\"diff_from_previous\":{\"added\":1,\"removed\":1},\"id\":\"9eb932b3-5133-4b4f-bce6-7289d23197a9\",\"message\":\"Saved version 2. Use base_version 2 for your next doc_edit or doc_replace.\",\"title\":\"UAT Antigravity\",\"url\":\"claudette-doc://9eb932b3-5133-4b4f-bce6-7289d23197a9/v2\",\"version\":2,\"warnings\":[]}",
  },
  {
    harness: "antigravity",
    label: "doc_edit conflict",
    toolName: "mcp__claudette__doc_edit",
    inputJson: "{\"base_version\":1,\"change_summary\":\"Attempted paragraph edit with stale base_version 1.\",\"edits\":[{\"new_string\":\"<p>This is the updated first paragraph from the stale-version test.</p>\",\"old_string\":\"<p>This is the first paragraph of the UAT Antigravity test document.</p>\"}],\"id\":\"9eb932b3-5133-4b4f-bce6-7289d23197a9\",\"toolSummary\":\"Test stale version edit conflict\"}",
    resultText: "{\"base_version\":1,\"changes_since\":[{\"author\":{\"chat_message_id\":\"ca9cb68e-3292-4acd-b26f-7196c267680d\",\"chat_session_id\":\"31eb134d-9110-4d9f-809e-00f6d185528e\",\"harness\":\"antigravity\",\"repository_id\":\"a0077ab0-f889-4619-903d-f7b2d00fa061\",\"repository_name\":\"repo\",\"workspace_id\":\"09d57a56-d4e0-48ef-ab72-b21080e52cb6\",\"workspace_name\":\"test-docs-create-htm\"},\"change_summary\":\"Updated the heading text for UAT verification.\",\"created_at\":\"2026-12-09T19:33:45.560333Z\",\"number\":2,\"source\":\"mcp\"}],\"current_version\":2,\"diff\":{\"added\":1,\"removed\":1},\"diff_summary\":\"+1 −1\",\"error\":\"version_conflict\",\"hint\":\"Call doc_get to read version 2, check your change still applies, then retry with base_version 2.\",\"message\":\"The document moved on from version 1 to 2; nothing was saved.\"}",
  },
];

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
