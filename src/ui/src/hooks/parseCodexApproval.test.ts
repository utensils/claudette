import { beforeEach, describe, expect, it } from "vitest";

import { useAppStore } from "../stores/useAppStore";
import { applyAgentPermissionPrompt, parseCodexApproval } from "./useAgentStream";

describe("parseCodexApproval — Pi file-change details", () => {
  it("surfaces operation, oldText, newText, and reason for Pi edit approvals", () => {
    // Regression: Pi's `edit` tool sends `operation` / `oldText` /
    // `newText` on every approval payload, but `parseCodexApproval`
    // previously only extracted `path` + `reason`, so the user had to
    // approve a mutation without ever seeing the proposed diff —
    // defeating the audit purpose of the prompt.
    const approval = parseCodexApproval(
      "chat-1",
      "tool-use-1",
      "CodexFileChangeApproval",
      {
        codexApprovalKind: "fileChange",
        codexMethod: "pi/tool/requestApproval",
        path: "/repo/src/app.ts",
        operation: "edit",
        oldText: "const x = 1;",
        newText: "const x = 2;",
        reason: "Pi requested a file edit.",
      },
    );
    expect(approval).not.toBeNull();
    expect(approval!.kind).toBe("fileChange");
    const labelMap = new Map(
      approval!.details.map((d) => [d.labelKey, d.value]),
    );
    expect(labelMap.get("path")).toBe("/repo/src/app.ts");
    expect(labelMap.get("operation")).toBe("edit");
    expect(labelMap.get("oldText")).toBe("const x = 1;");
    expect(labelMap.get("newText")).toBe("const x = 2;");
    expect(labelMap.get("reason")).toBe("Pi requested a file edit.");
  });

  it("surfaces only newText for Pi write approvals (no oldText)", () => {
    // The `write` tool replaces (or creates) a file's full contents, so
    // there's no `oldText` to display. `addDetail` drops empty values,
    // which keeps the card free of an `Replacing: ""` row that would
    // otherwise read as a sentinel meaning "empty file".
    const approval = parseCodexApproval(
      "chat-1",
      "tool-use-1",
      "CodexFileChangeApproval",
      {
        codexApprovalKind: "fileChange",
        codexMethod: "pi/tool/requestApproval",
        path: "/repo/new.ts",
        operation: "write",
        newText: "export const created = true;\n",
        reason: "Pi requested a file write.",
      },
    );
    expect(approval).not.toBeNull();
    const labels = approval!.details.map((d) => d.labelKey);
    expect(labels).toContain("operation");
    expect(labels).toContain("newText");
    expect(labels).not.toContain("oldText");
  });

  it("keeps Codex file-change approvals unchanged (no operation/oldText/newText fields)", () => {
    // Codex's own `CodexFileChangeApproval` payload only carries
    // `path` + `reason`. The new extractor uses `addDetail`'s
    // drop-empty behavior so the existing Codex flow renders exactly
    // as before — guard the existing contract against regression.
    const approval = parseCodexApproval(
      "chat-1",
      "tool-use-1",
      "CodexFileChangeApproval",
      {
        codexApprovalKind: "fileChange",
        path: "/repo/app.ts",
        reason: "Codex wants to edit this file.",
      },
    );
    expect(approval).not.toBeNull();
    const labels = approval!.details.map((d) => d.labelKey);
    expect(labels).toEqual(["path", "reason"]);
  });

  it("threads codexAgentLabel onto approval.agentLabel for Pi-originated prompts", () => {
    // Regression: the approval card's localized description
    // ("{{agent}} wants approval…") interpolates the agent name. Pi
    // sets `codexAgentLabel = "Pi"` so the user sees "Pi wants…" instead
    // of the historical Codex-only wording.
    const approval = parseCodexApproval(
      "chat-1",
      "tool-use-1",
      "CodexCommandApproval",
      {
        codexApprovalKind: "commandExecution",
        codexMethod: "pi/tool/requestApproval",
        codexAgentLabel: "Pi",
        command: "ls -la",
        cwd: "/repo",
        reason: "Pi requested command execution.",
      },
    );
    expect(approval).not.toBeNull();
    expect(approval!.agentLabel).toBe("Pi");
  });

  it("leaves agentLabel undefined for Codex approvals (preserves existing wording)", () => {
    // The Codex tool path doesn't emit `codexAgentLabel`. Keeping
    // `agentLabel` undefined lets the card fall back to its historical
    // "Codex" copy without locale changes for that flow.
    const approval = parseCodexApproval(
      "chat-1",
      "tool-use-1",
      "CodexCommandApproval",
      {
        codexApprovalKind: "commandExecution",
        command: "ls",
        cwd: "/repo",
        reason: "Codex wants to run this.",
      },
    );
    expect(approval).not.toBeNull();
    expect(approval!.agentLabel).toBeUndefined();
  });
});

describe("a pull request reviewer's post (Claude Code Bash request)", () => {
  const command = "gh pr comment 7 --body 'Looks good'";

  it("shows the whole command, asked by Claude", () => {
    const approval = parseCodexApproval("chat-1", "tool-1", "Bash", {
      command,
      // The model's own summary must not stand in for the command.
      description: "List files",
    });
    expect(approval).toMatchObject({
      kind: "commandExecution",
      agentLabel: "Claude",
      supportsDenyReason: true,
      details: [{ labelKey: "command", value: command }],
    });
  });

  it("shows no card without a command", () => {
    expect(parseCodexApproval("chat-1", "tool-1", "Bash", {})).toBeNull();
  });

  it("raises the approval card and the attention flag", () => {
    useAppStore.setState({ agentApprovals: {} });
    applyAgentPermissionPrompt({
      chat_session_id: "chat-1",
      tool_use_id: "tool-1",
      tool_name: "Bash",
      input: { command },
    });
    expect(useAppStore.getState().agentApprovals["chat-1"]).toMatchObject({
      toolUseId: "tool-1",
      details: [{ labelKey: "command", value: command }],
    });
  });
});

describe("a Claude tool request that needs approval", () => {
  beforeEach(() => useAppStore.setState({ agentApprovals: {}, queuedAgentApprovals: {} }));

  it("shows any tool with its whole input, without the host's own field", () => {
    const approval = parseCodexApproval("chat-1", "tool-1", "mcp__db__query", {
      sql: "drop table users",
      reason: "cleanup",
      subagent_run_id: "worker-1",
    });
    expect(approval).toMatchObject({ kind: "toolUse", agentLabel: "Claude", supportsDenyReason: true });
    expect(approval!.details[0]).toEqual({ labelKey: "tool", value: "mcp__db__query" });
    expect(JSON.parse(approval!.details[1].value)).toEqual({ sql: "drop table users", reason: "cleanup" });
  });

  it("shows a tool that takes no input", () => {
    expect(parseCodexApproval("chat-1", "tool-1", "mcp__db__reset", {})!.details).toEqual([
      { labelKey: "tool", value: "mcp__db__reset" },
    ]);
  });

  const ask = (id: string) =>
    applyAgentPermissionPrompt({
      chat_session_id: "chat-1",
      tool_use_id: id,
      tool_name: "Bash",
      input: { command: `echo ${id}` },
    });
  const shown = () => useAppStore.getState().agentApprovals["chat-1"]?.toolUseId;

  it("keeps parallel requests and shows the next once one is answered", () => {
    for (const id of ["a", "b", "b", "c"]) ask(id);
    const clear = useAppStore.getState().clearAgentApproval;
    expect(shown()).toBe("a");
    clear("chat-1", "b"); // answered elsewhere, while queued
    expect(shown()).toBe("a");
    clear("chat-1", "a");
    expect(shown()).toBe("c");
    clear("chat-1", "c");
    expect(shown()).toBeUndefined();
  });

  it("drops every request when the turn is over", () => {
    for (const id of ["a", "b"]) ask(id);
    useAppStore.getState().clearAgentApproval("chat-1");
    expect(shown()).toBeUndefined();
    expect(useAppStore.getState().queuedAgentApprovals["chat-1"]).toBeUndefined();
  });
});

describe("parseCodexApproval, ACP options", () => {
  const optionsOf = (input: Record<string, unknown>) =>
    parseCodexApproval("chat-1", "tool-1", "CodexCommandApproval", {
      codexApprovalKind: "commandExecution",
      codexMethod: "m",
      command: "git push",
      ...input,
    })!.options;

  it("keeps an empty list for an ACP agent, which can then only be denied", () => {
    expect(optionsOf({ acpMethod: "session/request_permission" })).toEqual([]);
  });

  it("has no list for an agent without ACP options", () => {
    expect(optionsOf({})).toBeUndefined();
  });
});
