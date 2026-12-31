import { describe, expect, it } from "vitest";
import { acpOptionsOf, questionsOf, requestOf } from "./pending";

describe("requestOf", () => {
  it("shows a Bash request's command uncut", () => {
    const command = `echo ${"a".repeat(400)} && rm -rf ~/x`;
    expect(requestOf("Bash", { command, description: "tidy" })).toBe(command);
  });

  it("shows another Claude tool's whole input, without the host's own field", () => {
    const shown = requestOf("mcp__db__query", { path: "main.db", sql: "DROP TABLE t", subagent_run_id: "run-1" });
    expect(JSON.parse(shown ?? "")).toEqual({ path: "main.db", sql: "DROP TABLE t" });
    expect(requestOf("mcp__x__y", {})).toBeNull();
  });

  it.each(["codexMethod", "acpMethod"])("does not let an agent hide a request by adding %s", (key) => {
    expect(requestOf("mcp__db__query", { path: "main.db", sql: "DROP TABLE t", [key]: "x" })).toContain("DROP TABLE t");
  });

  it("names what a Codex or ACP request acts on, with its security warning", () => {
    expect(requestOf("CodexCommandApproval", { codexMethod: "m", command: "git push", cwd: "/w" })).toBe("git push");
    expect(requestOf("CodexCommandApproval", { acpMethod: "m", command: "git push", securityWarning: "Pushes to main" })).toBe(
      "git push\n\nPushes to main",
    );
    const files = requestOf("CodexFileChangeApproval", { codexMethod: "m", acpOptions: [{ _meta: 1 }], grantRoot: "/etc" });
    expect(JSON.parse(files ?? "")).toEqual({ grantRoot: "/etc" });
  });
});

describe("acpOptionsOf", () => {
  it("leaves an option's id as the agent sent it, and skips a blank one", () => {
    const acpOptions = [{ optionId: " a ", kind: "allow_once" }, { optionId: " ", kind: "allow_once" }];
    expect(acpOptionsOf({ acpOptions })).toEqual([{ optionId: " a ", kind: "allow_once", name: null }]);
  });
});

describe("questionsOf", () => {
  it("reads an option's id and kind from an ACP agent only", () => {
    const options = [{ label: "Go", optionId: "a", kind: "allow_always" }];
    const input = { questions: [{ question: "Go on?", options }] };
    const plain = { label: "Go", description: null };
    expect(questionsOf(input)[0].options).toEqual([plain]);
    expect(questionsOf({ ...input, acpMethod: "m" })[0].options).toEqual([{ ...plain, optionId: "a", kind: "allow_always" }]);
  });
});
