// One normaliser for document tool calls, whichever harness made them.
//
// The three harnesses record the same MCP call differently in a
// `ToolActivity` (see `docToolCall.test.ts` for one recorded shape each):
//
// - Claude Code: `mcp__claudette__doc_create`; the result is the MCP content
//   array, stringified (`[{"type":"text","text":"{…}"}, …]`).
// - Codex: `mcp__claudette__doc_create` (built from `server` + `tool` in
//   `codex_item_tool_use`); the result is the app server's `result` object
//   (`{"content":[…],"structuredContent":…}`), or its `error` object
//   (`{"message":"…"}`), stringified.
// - Antigravity (ACP): normalised to `mcp__claudette__doc_create`, though
//   rows persisted before that kept `mcp_claudette_doc_create`; the result is
//   the text blocks joined with newlines (`extract_acp_tool_output`), so the
//   compact JSON body is the first line.
//
// Everything here comes from the agent: callers render it as text only.

import type { ToolActivity } from "../../../stores/useAppStore";
import { parseMcpToolName } from "../mcpToolName";

export const DOC_TOOL_NAMES = [
  "doc_search",
  "doc_guide",
  "doc_create",
  "doc_edit",
  "doc_replace",
  "doc_get",
  "doc_versions",
  "doc_update_meta",
] as const;

export type DocToolName = (typeof DOC_TOOL_NAMES)[number];

/** The tools that write a version, and so render as a card. */
export const DOC_CARD_TOOLS: ReadonlySet<DocToolName> = new Set([
  "doc_create",
  "doc_edit",
  "doc_replace",
]);

/** The MCP server the document tools are registered on (D8). */
const DOC_SERVER = "claudette";

export type JsonRecord = Record<string, unknown>;

export type DocToolResult =
  /** No result yet: in flight, or cut off. */
  | { state: "pending" }
  | { state: "ok"; body: JsonRecord }
  /** A `DocumentError::body()`: `{ error, message, hint?, … }`. */
  | { state: "error"; body: JsonRecord; code: string; message: string }
  /** A result with no JSON body (a harness-level failure, or a shape we do
   *  not know). `text` is the raw text, for a quiet message. */
  | { state: "unreadable"; text: string };

export interface DocToolCall {
  tool: DocToolName;
  /** The arguments, or `null` while they are still streaming (or unparseable). */
  input: JsonRecord | null;
  result: DocToolResult;
}

type ActivityShape = Pick<ToolActivity, "toolName" | "inputJson" | "resultText">;

/** The bare document tool a tool name calls, or `null` for any other tool. */
export function docToolName(toolName: string): DocToolName | null {
  const parsed = parseMcpToolName(toolName);
  if (!parsed || parsed.server !== DOC_SERVER) return null;
  return (DOC_TOOL_NAMES as readonly string[]).includes(parsed.tool)
    ? (parsed.tool as DocToolName)
    : null;
}

export function isDocCardActivity(activity: Pick<ToolActivity, "toolName">): boolean {
  const tool = docToolName(activity.toolName);
  return tool !== null && DOC_CARD_TOOLS.has(tool);
}

export function normalizeDocToolCall(activity: ActivityShape): DocToolCall | null {
  const tool = docToolName(activity.toolName);
  if (!tool) return null;
  return {
    tool,
    input: parseRecord(activity.inputJson),
    result: normalizeResult(activity.resultText),
  };
}

function normalizeResult(resultText: string): DocToolResult {
  if (!resultText) return { state: "pending" };
  const first = firstTextBlock(resultText);
  const body = first === null ? null : parseBody(first);
  if (!body) return { state: "unreadable", text: first ?? resultText };
  if (typeof body.error === "string") {
    return {
      state: "error",
      body,
      code: body.error,
      message: typeof body.message === "string" ? body.message : "",
    };
  }
  return { state: "ok", body };
}

/** The first text block of a result, in any harness's wrapping. */
function firstTextBlock(resultText: string): string | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(resultText);
  } catch {
    // ACP: plain text, blocks joined with newlines.
    return resultText;
  }
  if (typeof parsed === "string") return parsed;
  if (Array.isArray(parsed)) return firstTextOf(parsed);
  if (isRecord(parsed)) {
    // Codex `result`: `{ content: [...] }`.
    if (Array.isArray(parsed.content)) return firstTextOf(parsed.content);
    // The body itself (an ACP `rawOutput` that was already JSON).
    if (typeof parsed.error === "string" || "warnings" in parsed) return resultText;
    // Codex `error`: `{ message }`; the message may itself be a body.
    if (typeof parsed.message === "string") return parsed.message;
  }
  return null;
}

function firstTextOf(blocks: unknown[]): string | null {
  for (const block of blocks) {
    if (typeof block === "string") return block;
    if (isRecord(block) && block.type === "text" && typeof block.text === "string") {
      return block.text;
    }
  }
  return null;
}

/** Block 1 is compact JSON. In the ACP join, later blocks follow a newline,
 *  and compact JSON never contains a raw newline. */
function parseBody(text: string): JsonRecord | null {
  const whole = parseRecord(text);
  if (whole) return whole;
  const newline = text.indexOf("\n");
  return newline > 0 ? parseRecord(text.slice(0, newline)) : null;
}

function parseRecord(text: string | null | undefined): JsonRecord | null {
  if (!text) return null;
  try {
    const value: unknown = JSON.parse(text);
    return isRecord(value) ? value : null;
  } catch {
    return null;
  }
}

export function isRecord(value: unknown): value is JsonRecord {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function stringField(record: JsonRecord | null, key: string): string | null {
  const value = record?.[key];
  return typeof value === "string" ? value : null;
}

/** A positive integer field (versions, counts start at 1 or 0). */
export function intField(record: JsonRecord | null, key: string): number | null {
  const value = record?.[key];
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : null;
}

export interface DocWarning {
  code: string;
  message: string;
  host: string | null;
}

/** `warnings: [{ code, message, host? }]` (D6, D20). Malformed entries are
 *  dropped rather than shown. */
export function warningsField(record: JsonRecord | null): DocWarning[] {
  const raw = record?.warnings;
  if (!Array.isArray(raw)) return [];
  const out: DocWarning[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) continue;
    const message = stringField(entry, "message");
    if (!message) continue;
    out.push({
      code: stringField(entry, "code") ?? "",
      message,
      host: stringField(entry, "host"),
    });
  }
  return out;
}

// D3: ids are TEXT UUIDs. Anything else never reaches an open action.
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

export function isDocumentId(value: unknown): value is string {
  return typeof value === "string" && UUID_RE.test(value);
}

export function isVersionNumber(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value >= 1;
}
