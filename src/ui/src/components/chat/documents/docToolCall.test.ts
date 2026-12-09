import { describe, expect, it } from "vitest";
import {
  docToolName,
  isDocCardActivity,
  normalizeDocToolCall,
  warningsField,
} from "./docToolCall";
import {
  CREATE_HTML,
  DOC_ID,
  HARNESSES,
  conflictBody,
  createInput,
  createdBody,
  docActivity,
  wrapResult,
} from "./docToolShapes.test-util";

describe("docToolName", () => {
  it("recognises the claudette server's tools in every harness spelling", () => {
    expect(docToolName("mcp__claudette__doc_create")).toBe("doc_create");
    expect(docToolName("mcp_claudette_doc_update_meta")).toBe("doc_update_meta");
  });

  it("ignores other servers and other claudette tools", () => {
    expect(docToolName("mcp__other__doc_create")).toBeNull();
    expect(docToolName("mcp__claudette__send_to_user")).toBeNull();
    expect(docToolName("doc_create")).toBeNull();
  });

  it("makes cards only for the tools that write a version", () => {
    expect(isDocCardActivity({ toolName: "mcp__claudette__doc_edit" })).toBe(true);
    expect(isDocCardActivity({ toolName: "mcp__claudette__doc_replace" })).toBe(true);
    expect(isDocCardActivity({ toolName: "mcp__claudette__doc_get" })).toBe(false);
  });
});

describe("normalizeDocToolCall", () => {
  for (const harness of HARNESSES) {
    it(`reads a ${harness} doc_create result`, () => {
      const activity = docActivity(
        harness,
        "doc_create",
        createInput(),
        wrapResult(harness, [createdBody()]),
      );
      const call = normalizeDocToolCall(activity);
      expect(call?.tool).toBe("doc_create");
      expect(call?.input?.html).toBe(CREATE_HTML);
      expect(call?.result.state).toBe("ok");
      if (call?.result.state !== "ok") return;
      expect(call.result.body.id).toBe(DOC_ID);
      expect(call.result.body.version).toBe(1);
    });

    it(`reads a ${harness} version conflict`, () => {
      const activity = docActivity(
        harness,
        "doc_edit",
        "{}",
        wrapResult(harness, [conflictBody(1, 2)], true),
      );
      const call = normalizeDocToolCall(activity);
      expect(call?.result.state).toBe("error");
      if (call?.result.state !== "error") return;
      expect(call.result.code).toBe("version_conflict");
      expect(call.result.body.current_version).toBe(2);
    });
  }

  it("reads block 1 of a multi-block result, with the HTML after it", () => {
    const body = JSON.stringify({ id: DOC_ID, version: 2, title: "T", warnings: [] });
    for (const harness of HARNESSES) {
      const call = normalizeDocToolCall(
        docActivity(harness, "doc_get", "{}", wrapResult(harness, [body, "<p>a\nb</p>"])),
      );
      expect(call?.result.state, harness).toBe("ok");
    }
  });

  it("reads a Claude Code is_error result delivered as a bare string", () => {
    // The CLI may send an error tool_result's content as a string, which
    // useAgentStream stores as is.
    const call = normalizeDocToolCall(
      docActivity("claude_code", "doc_edit", "{}", conflictBody(1, 2)),
    );
    expect(call?.result.state).toBe("error");
  });

  it("reads Antigravity rows persisted before name normalisation", () => {
    const call = normalizeDocToolCall(
      docActivity("antigravity", "doc_create", createInput(), createdBody(), {
        legacyAcp: true,
      }),
    );
    expect(call?.tool).toBe("doc_create");
    expect(call?.result.state).toBe("ok");
  });

  it("reads a Codex isError result that still carries content", () => {
    const resultText = JSON.stringify({
      content: [{ type: "text", text: conflictBody(1, 3) }],
      structuredContent: null,
    });
    const call = normalizeDocToolCall(docActivity("codex", "doc_edit", "{}", resultText));
    expect(call?.result.state).toBe("error");
  });

  it("reads a Codex error object whose message is the documented body", () => {
    const call = normalizeDocToolCall(
      docActivity("codex", "doc_edit", "{}", JSON.stringify({ message: conflictBody(1, 2) })),
    );
    expect(call?.result.state).toBe("error");
  });

  it("marks Codex's status-only result unreadable (codex_item_result_content's fallback)", () => {
    const call = normalizeDocToolCall(
      docActivity("codex", "doc_create", createInput(), JSON.stringify({ status: "completed" })),
    );
    expect(call?.result.state).toBe("unreadable");
  });

  it("keeps a call with no result pending, and an unknown result unreadable", () => {
    expect(normalizeDocToolCall(docActivity("codex", "doc_create", "", ""))?.result).toEqual({
      state: "pending",
    });
    const odd = normalizeDocToolCall(
      docActivity("codex", "doc_create", "{}", JSON.stringify({ message: "tool call timed out" })),
    );
    expect(odd?.result).toEqual({ state: "unreadable", text: "tool call timed out" });
  });

  it("leaves the input null while it is still streaming", () => {
    const call = normalizeDocToolCall(
      docActivity("claude_code", "doc_create", '{"title":"Plan","html":"<p>', ""),
    );
    expect(call?.input).toBeNull();
  });
});

describe("warningsField", () => {
  it("keeps well-formed warnings and drops the rest", () => {
    expect(
      warningsField({
        warnings: [
          { code: "blocked_script_host", message: "cdn.plot.ly is not allowed", host: "cdn.plot.ly" },
          { code: "insecure_url", message: "http:// is blocked" },
          { code: "x" },
          "nope",
          { code: "y", message: "bad host", host: 42 },
        ],
      }),
    ).toEqual([
      { code: "blocked_script_host", message: "cdn.plot.ly is not allowed", host: "cdn.plot.ly" },
      { code: "insecure_url", message: "http:// is blocked", host: null },
      { code: "y", message: "bad host", host: null },
    ]);
  });
});
