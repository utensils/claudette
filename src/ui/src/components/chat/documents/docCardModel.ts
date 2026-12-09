// What a document card shows, derived from one normalised tool call. Pure:
// the card component only renders this.

import type { ToolActivity } from "../../../stores/useAppStore";
import {
  intField,
  isDocumentId,
  isVersionNumber,
  normalizeDocToolCall,
  stringField,
  warningsField,
  type DocToolCall,
  type DocToolName,
  type DocWarning,
  type JsonRecord,
} from "./docToolCall";

export type DocCardModel =
  | {
      kind: "writing";
      tool: DocToolName;
      title: string | null;
      documentId: string | null;
      /** UTF-8 bytes of tool input received so far, only while the input is
       *  still streaming (Claude Code). Harnesses that deliver the input
       *  whole never set it. */
      streamedBytes: number | null;
    }
  | { kind: "interrupted"; tool: DocToolName; title: string | null; documentId: string | null }
  | {
      kind: "published";
      documentId: string | null;
      version: number | null;
      title: string | null;
      description: string | null;
      byteSize: number | null;
      libraries: string[];
      warnings: DocWarning[];
    }
  | {
      kind: "revision";
      documentId: string | null;
      fromVersion: number | null;
      version: number | null;
      title: string | null;
      added: number | null;
      removed: number | null;
      changeSummary: string | null;
      warnings: DocWarning[];
    }
  | {
      kind: "conflict";
      documentId: string | null;
      staleVersion: number | null;
      currentVersion: number | null;
    }
  | {
      kind: "failed";
      tool: DocToolName;
      documentId: string | null;
      title: string | null;
      /** The tool's error message, or the raw text of an unreadable result. */
      message: string;
    };

type ActivityShape = Pick<ToolActivity, "toolName" | "inputJson" | "resultText">;

/**
 * @param live the activity belongs to the running turn. A call with no result
 *   is being written while the turn runs, and was cut off once it ended.
 */
export function docCardModel(activity: ActivityShape, live: boolean): DocCardModel | null {
  const call = normalizeDocToolCall(activity);
  if (!call) return null;
  const { tool, input, result } = call;
  const inputId = idOrNull(stringField(input, "id") ?? partialStringField(activity.inputJson, "id"));
  const inputTitle = stringField(input, "title") ?? partialStringField(activity.inputJson, "title");

  if (result.state === "pending") {
    if (!live) return { kind: "interrupted", tool, title: inputTitle, documentId: inputId };
    return {
      kind: "writing",
      tool,
      title: inputTitle,
      documentId: inputId,
      streamedBytes: input === null && activity.inputJson ? utf8Length(activity.inputJson) : null,
    };
  }

  if (result.state === "unreadable") {
    return { kind: "failed", tool, documentId: inputId, title: inputTitle, message: result.text };
  }

  if (result.state === "error") {
    if (result.code === "version_conflict" && tool !== "doc_create") {
      return {
        kind: "conflict",
        documentId: inputId,
        staleVersion: intField(result.body, "base_version") ?? intField(input, "base_version"),
        currentVersion: intField(result.body, "current_version"),
      };
    }
    return { kind: "failed", tool, documentId: inputId, title: inputTitle, message: result.message };
  }

  const body = result.body;
  const documentId = idOrNull(stringField(body, "id")) ?? inputId;
  const version = versionOrNull(intField(body, "version"));
  const title = stringField(body, "title") ?? inputTitle;
  const warnings = warningsField(body);

  if (tool === "doc_create") {
    const html = stringField(input, "html");
    return {
      kind: "published",
      documentId,
      version,
      title,
      description: stringField(input, "description"),
      byteSize: html === null ? null : utf8Length(html),
      libraries: html === null ? [] : librariesFromHtml(html),
      warnings,
    };
  }

  const diff = recordField(body, "diff_from_previous");
  const base = versionOrNull(intField(input, "base_version"));
  return {
    kind: "revision",
    documentId,
    fromVersion: base ?? (version !== null && version > 1 ? version - 1 : null),
    version,
    title,
    added: intField(diff, "added"),
    removed: intField(diff, "removed"),
    changeSummary: stringField(input, "change_summary"),
    warnings,
  };
}

/** The later save that retried a refused edit: the first successful
 *  `doc_edit` or `doc_replace` on the same document after the conflict, in
 *  transcript order. `from` is the version it was based on. */
export function findConflictRetry(
  activities: readonly ToolActivity[],
  conflictToolUseId: string,
  documentId: string,
): { from: number; to: number } | null {
  const start = activities.findIndex((a) => a.toolUseId === conflictToolUseId);
  if (start < 0) return null;
  for (const activity of activities.slice(start + 1)) {
    const call = normalizeDocToolCall(activity);
    if (!call || (call.tool !== "doc_edit" && call.tool !== "doc_replace")) continue;
    if (call.result.state !== "ok") continue;
    const id = stringField(call.result.body, "id") ?? stringField(call.input, "id");
    if (id !== documentId) continue;
    const to = versionOrNull(intField(call.result.body, "version"));
    if (to === null) continue;
    const from = versionOrNull(intField(call.input, "base_version")) ?? (to > 1 ? to - 1 : null);
    return from === null ? null : { from, to };
  }
  return null;
}

/** A one-line summary for the compact rows (`doc_search`, `doc_guide`,
 *  `doc_get`, `doc_versions`, `doc_update_meta`), or `null` to keep the
 *  generic row's own summary (in flight, or not a document tool). */
export type RowSummaryKey =
  | "chat.row_failed"
  | "chat.row_search_none"
  | "chat.row_search_hits"
  | "chat.row_guide"
  | "chat.version"
  | "chat.row_versions"
  | "chat.row_meta_saved";

export function docCompactSummary(
  call: DocToolCall,
  t: (key: RowSummaryKey, options?: Record<string, string | number>) => string,
): string | null {
  const { tool, result } = call;
  if (result.state === "pending") return null;
  if (result.state === "unreadable") return null;
  if (result.state === "error") {
    return t("chat.row_failed", { message: firstLine(result.message) || result.code });
  }
  const body = result.body;
  switch (tool) {
    case "doc_search": {
      const count = intField(body, "count") ?? 0;
      if (count === 0) return t("chat.row_search_none");
      const results = Array.isArray(body.results) ? body.results : [];
      const firstTitle = stringField(recordOrNull(results[0]), "title");
      const hits = t("chat.row_search_hits", { count });
      return firstTitle ? `${hits} · ${firstLine(firstTitle)}` : hits;
    }
    case "doc_guide":
      return t("chat.row_guide");
    case "doc_get":
      return withTitle(body, t("chat.version", { version: intField(body, "version") ?? "?" }));
    case "doc_versions": {
      const versions = Array.isArray(body.versions) ? body.versions.length : 0;
      return t("chat.row_versions", { count: versions });
    }
    case "doc_update_meta":
      return withTitle(body, t("chat.row_meta_saved"));
    default:
      return null;
  }
}

function withTitle(body: JsonRecord, rest: string): string {
  const title = stringField(body, "title");
  return title ? `${firstLine(title)} · ${rest}` : rest;
}

function firstLine(text: string): string {
  const line = text.split("\n", 1)[0] ?? "";
  return line.length > 120 ? `${line.slice(0, 119)}…` : line;
}

function recordField(record: JsonRecord, key: string): JsonRecord | null {
  return recordOrNull(record[key]);
}

function recordOrNull(value: unknown): JsonRecord | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as JsonRecord)
    : null;
}

function idOrNull(value: string | null): string | null {
  return isDocumentId(value) ? value : null;
}

function versionOrNull(value: number | null): number | null {
  return isVersionNumber(value) ? value : null;
}

export function utf8Length(text: string): number {
  return new TextEncoder().encode(text).length;
}

/**
 * A string field from JSON that may still be streaming: the closed value if
 * it is complete, `null` otherwise. Used for the title while Claude Code
 * streams the tool input; it never parses the (possibly huge) whole input.
 */
export function partialStringField(json: string, key: string): string | null {
  if (!json) return null;
  const match = new RegExp(`"${key}"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)"`).exec(json);
  if (!match) return null;
  try {
    const value: unknown = JSON.parse(`"${match[1]}"`);
    return typeof value === "string" ? value : null;
  } catch {
    return null;
  }
}

const SCRIPT_SRC_RE = /<script\b[^>]*?\bsrc\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))/gi;
const MAX_LIBRARIES = 4;

/**
 * Display names of the scripts a document loads from the network, e.g.
 * `chart.js` from `https://cdn.jsdelivr.net/npm/chart.js@4`. Best effort and
 * for display only: names come from the agent's HTML.
 */
export function librariesFromHtml(html: string): string[] {
  const names: string[] = [];
  for (const match of html.matchAll(SCRIPT_SRC_RE)) {
    const name = libraryName(match[1] ?? match[2] ?? match[3] ?? "");
    if (name && !names.includes(name)) names.push(name);
    if (names.length >= MAX_LIBRARIES) break;
  }
  return names;
}

function libraryName(src: string): string | null {
  let url: URL;
  try {
    url = new URL(src);
  } catch {
    return null;
  }
  if (url.protocol !== "https:" && url.protocol !== "http:") return null;
  const parts = url.pathname.split("/").filter(Boolean).map(safeDecode);
  const pkg = (segments: string[]) => {
    const [first, second] = segments;
    if (!first) return null;
    const name = first.startsWith("@") && second ? `${first}/${second}` : first;
    return stripVersion(name);
  };
  let name: string | null = null;
  if (url.hostname === "cdn.jsdelivr.net" && parts[0] === "npm") name = pkg(parts.slice(1));
  else if (url.hostname === "cdn.jsdelivr.net" && parts[0] === "gh") name = parts[2] ? stripVersion(parts[2]) : null;
  else if (url.hostname === "unpkg.com") name = pkg(parts);
  else if (url.hostname === "cdnjs.cloudflare.com" && parts[0] === "ajax" && parts[1] === "libs") {
    name = parts[2] ?? null;
  } else {
    const file = parts[parts.length - 1];
    // `plotly-2.27.0.min.js` → `plotly`.
    name = file
      ? file.replace(/(\.min)?\.m?js$/i, "").replace(/[-@.]v?\d+(\.\d+)*$/i, "") || file
      : url.hostname;
  }
  return name ? name.slice(0, 60) : null;
}

function stripVersion(name: string): string {
  const at = name.indexOf("@", 1);
  return at > 0 ? name.slice(0, at) : name;
}

function safeDecode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}
