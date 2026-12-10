import { describe, expect, it } from "vitest";
import {
  docCardModel,
  docCompactSummary,
  findConflictRetry,
  librariesFromHtml,
  partialStringField,
} from "./docCardModel";
import { normalizeDocToolCall } from "./docToolCall";
import {
  CREATE_HTML,
  DOC_ID,
  HARNESSES,
  OTHER_DOC_ID,
  conflictBody,
  createInput,
  createdBody,
  docActivity,
  editInput,
  editedBody,
  wrapResult,
} from "./docToolShapes.test-util";

describe("docCardModel", () => {
  it("is writing while a live call has no result, with bytes only while input streams", () => {
    const streaming = docActivity(
      "claude_code",
      "doc_create",
      '{"title":"Checkout got slower","html":"<p>héllo',
      "",
    );
    expect(docCardModel(streaming, true)).toEqual({
      kind: "writing",
      tool: "doc_create",
      title: "Checkout got slower",
      documentId: null,
      streamedBytes: new TextEncoder().encode(streaming.inputJson).length,
    });
    // Codex and Antigravity deliver the input whole: no counter.
    const whole = docActivity("codex", "doc_create", createInput(), "");
    expect(docCardModel(whole, true)).toMatchObject({ kind: "writing", streamedBytes: null });
  });

  it("knows a streamed revision's document before its input completes", () => {
    const activity = docActivity(
      "claude_code",
      "doc_replace",
      `{"id":"${DOC_ID}","base_version":2,"html":"<p>`,
      "",
    );
    expect(docCardModel(activity, true)).toMatchObject({ kind: "writing", documentId: DOC_ID });
  });

  it("has no card for a call with no result once the turn has ended", () => {
    // Antigravity sends "" for a completed call with no text
    // (src/agent/acp/mod.rs:1675): writing while live, the ordinary row after.
    const activity = docActivity("antigravity", "doc_create", createInput(), "");
    expect(docCardModel(activity, true)).toMatchObject({ kind: "writing" });
    expect(docCardModel(activity, false)).toBeNull();
  });

  it("has no card for a result that is not the documented shape", () => {
    // Codex sends {"status":"completed"} for an item with neither result nor
    // error (codex_item_result_content).
    const status = docActivity("codex", "doc_create", createInput(), JSON.stringify({ status: "completed" }));
    expect(docCardModel(status, true)).toBeNull();
    expect(docCardModel(status, false)).toBeNull();
    const text = docActivity("claude_code", "doc_edit", editInput(1), "Output too large; saved to a file.");
    expect(docCardModel(text, false)).toBeNull();
  });

  for (const harness of HARNESSES) {
    it(`builds the published card from a ${harness} doc_create`, () => {
      const activity = docActivity(harness, "doc_create", createInput(), wrapResult(harness, [createdBody()]));
      expect(docCardModel(activity, false)).toEqual({
        kind: "published",
        documentId: DOC_ID,
        version: 1,
        title: "Checkout got slower in 2.4",
        description: "Address lookups explain the p95 jump.",
        byteSize: CREATE_HTML.length,
        libraries: ["chart.js"],
        warnings: [],
        notes: [],
      });
    });

    it(`builds the revision card from a ${harness} doc_edit`, () => {
      const activity = docActivity(harness, "doc_edit", editInput(1), wrapResult(harness, [editedBody()]));
      expect(docCardModel(activity, false)).toEqual({
        kind: "revision",
        documentId: DOC_ID,
        fromVersion: 1,
        version: 2,
        title: "Checkout got slower in 2.4",
        added: 6,
        removed: 1,
        changeSummary: "Add p99 to the latency toggle",
        warnings: [],
        notes: [],
      });
    });

    it(`builds the conflict card from a ${harness} stale edit`, () => {
      const activity = docActivity(harness, "doc_edit", editInput(2), wrapResult(harness, [conflictBody(2, 3)], true));
      expect(docCardModel(activity, false)).toEqual({
        kind: "conflict",
        documentId: DOC_ID,
        staleVersion: 2,
        currentVersion: 3,
      });
    });
  }

  it("carries warnings with their hosts onto the card", () => {
    const warnings = [
      { code: "blocked_script_host", message: "cdn.plot.ly is not on the allowlist", host: "cdn.plot.ly" },
    ];
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [createdBody({ warnings })]),
    );
    expect(docCardModel(activity, false)).toMatchObject({
      kind: "published",
      warnings: [{ code: "blocked_script_host", message: "cdn.plot.ly is not on the allowlist", host: "cdn.plot.ly" }],
    });
  });

  it("is failed with the tool's message for other errors", () => {
    const body = JSON.stringify({
      error: "edit_failed",
      index: 0,
      matches: 2,
      message: "Edit 0: old_string matched 2 times; it must match exactly once. Nothing was saved.",
    });
    const activity = docActivity("codex", "doc_edit", editInput(1), wrapResult("codex", [body], true));
    expect(docCardModel(activity, false)).toMatchObject({
      kind: "failed",
      documentId: DOC_ID,
      message: "Edit 0: old_string matched 2 times; it must match exactly once. Nothing was saved.",
    });
  });

  it("never trusts an id that is not a UUID", () => {
    const activity = docActivity(
      "claude_code",
      "doc_create",
      createInput(),
      wrapResult("claude_code", [createdBody({ id: "../../etc" })]),
    );
    expect(docCardModel(activity, false)).toMatchObject({ kind: "published", documentId: null });
  });

  it("is null for other tools", () => {
    const activity = docActivity("claude_code", "doc_create", "{}", "");
    expect(docCardModel({ ...activity, toolName: "mcp__other__doc_create" }, true)).toBeNull();
  });
});

describe("findConflictRetry", () => {
  it("finds the first later successful edit of the same document", () => {
    const conflict = docActivity("codex", "doc_edit", editInput(2), wrapResult("codex", [conflictBody(2, 3)], true));
    const otherDoc = docActivity(
      "codex",
      "doc_edit",
      JSON.stringify({ id: OTHER_DOC_ID, base_version: 3, edits: [], change_summary: "x" }),
      wrapResult("codex", [editedBody({ id: OTHER_DOC_ID, version: 4 })]),
    );
    const failedRetry = docActivity("codex", "doc_edit", editInput(3), wrapResult("codex", [conflictBody(3, 4)], true));
    const retry = docActivity("codex", "doc_edit", editInput(4), wrapResult("codex", [editedBody({ version: 5 })]));
    const activities = [conflict, otherDoc, failedRetry, retry];
    expect(findConflictRetry(activities, conflict.toolUseId, DOC_ID)).toEqual({ from: 4, to: 5 });
    expect(findConflictRetry([retry, conflict], conflict.toolUseId, DOC_ID)).toBeNull();
  });
});

describe("docCompactSummary", () => {
  const t = (key: string, options?: Record<string, string | number>) =>
    options ? `${key} ${JSON.stringify(options)}` : key;
  const summary = (tool: string, body: unknown) => {
    const call = normalizeDocToolCall(
      docActivity("claude_code", tool, "{}", wrapResult("claude_code", [JSON.stringify(body)])),
    );
    return call ? docCompactSummary(call, t) : null;
  };

  it("summarises each read tool from its result", () => {
    expect(
      summary("doc_search", { count: 2, results: [{ title: "Checkout latency, 2.3" }], scope: "repo", warnings: [] }),
    ).toBe('chat.row_search_hits {"count":2} · Checkout latency, 2.3');
    expect(summary("doc_search", { count: 0, results: [], warnings: [] })).toBe("chat.row_search_none");
    expect(summary("doc_guide", { cdn_allowlist: [], warnings: [] })).toBe("chat.row_guide");
    expect(summary("doc_get", { title: "Plan", version: 3, warnings: [] })).toBe('Plan · chat.version {"version":3}');
    expect(summary("doc_versions", { versions: [{}, {}], warnings: [] })).toBe('chat.row_versions {"count":2}');
    expect(summary("doc_update_meta", { title: "Ship plan", warnings: [] })).toBe("Ship plan · chat.row_meta_saved");
    expect(summary("doc_get", { error: "not_found", message: "No document with id nope." })).toBe(
      'chat.row_failed {"message":"No document with id nope."}',
    );
  });

  it("keeps the generic summary while the call is in flight", () => {
    const call = normalizeDocToolCall(docActivity("codex", "doc_search", '{"query":"x"}', ""));
    expect(call && docCompactSummary(call, t)).toBeNull();
  });
});

describe("library scan", () => {
  // Quadratic before the fix: a lazy `[^>]*?` per `<script` with no `>`.
  // 1 MB took far longer than this bound; linear takes milliseconds.
  const BOUND_MS = 1500;
  for (const [label, html] of [
    ["unclosed tags", "<script ".repeat(131072)],
    ["unclosed quotes", '<script src="'.repeat(80660)],
    ["unclosed src without quotes", "<script src=a ".repeat(74898)],
  ] as const) {
    it(`stays linear on 1 MB of ${label}`, () => {
      const started = performance.now();
      librariesFromHtml(html);
      expect(performance.now() - started).toBeLessThan(BOUND_MS);
    });
  }

  it("stays linear on 1 MB of unterminated title keys", () => {
    const json = '{"title":"' + 'x'.repeat(10) + '","title":"'.repeat(80000);
    const started = performance.now();
    partialStringField(json, "title");
    partialStringField(`{"title":"${"y".repeat(1_000_000)}`, "title");
    expect(performance.now() - started).toBeLessThan(BOUND_MS);
  });

  it("ignores scripts past the scanned prefix", () => {
    const html = `${" ".repeat(300 * 1024)}<script src="https://cdn.jsdelivr.net/npm/late@1"></script>`;
    expect(librariesFromHtml(html)).toEqual([]);
  });
});

describe("helpers", () => {
  it("reads a closed string field from partial JSON", () => {
    expect(partialStringField('{"title":"A \\"quoted\\" plan","html":"<p', "title")).toBe('A "quoted" plan');
    expect(partialStringField('{"title":"Unfinish', "title")).toBeNull();
    expect(partialStringField('{"html":"<div class=\\"title\\">', "title")).toBeNull();
  });

  it("names the libraries a document loads", () => {
    expect(
      librariesFromHtml(`
        <script src="https://cdn.jsdelivr.net/npm/chart.js@4"></script>
        <script src='https://unpkg.com/@observablehq/plot@0.6/dist/plot.umd.min.js'></script>
        <script src=https://cdnjs.cloudflare.com/ajax/libs/d3/7.8.5/d3.min.js></script>
        <script src="https://example.com/js/mermaid.min.js"></script>
        <script src="https://cdn.plot.ly/plotly-2.27.0.min.js"></script>
        <script src="https://cdn.jsdelivr.net/npm/chart.js@4/extra.js"></script>
        <script>inline()</script>
        <script src="javascript:alert(1)"></script>
      `),
    ).toEqual(["chart.js", "@observablehq/plot", "d3", "mermaid"]);
    expect(librariesFromHtml('<script src="https://cdn.plot.ly/plotly-2.27.0.min.js"></script>')).toEqual([
      "plotly",
    ]);
  });
});
