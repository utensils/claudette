import { describe, expect, it } from "vitest";
import {
  AGENT_ACTION_TARGET_MAX,
  agentActionText,
  formatAgentAction,
  resultFirstLine,
} from "./agentLatestAction";

const text = (tool: string, input: unknown, root?: string) =>
  agentActionText(formatAgentAction(tool, input, root));

describe("formatAgentAction", () => {
  it("shows a Bash command's first line", () => {
    expect(text("Bash", { command: "git diff --name-only --diff-filter=U\necho done" })).toBe(
      "Bash · git diff --name-only --diff-filter=U",
    );
  });

  it("shows a Read path relative to the worktree, with its line offset", () => {
    expect(text("Read", { file_path: "/repo/src/agent/session.rs", offset: 214 }, "/repo")).toBe(
      "Read · src/agent/session.rs:214",
    );
    expect(text("Read", { file_path: "/repo/README.md" }, "/repo")).toBe("Read · README.md");
  });

  it("shows a Grep pattern in quotes and where it searched", () => {
    expect(text("Grep", { pattern: "rounds", path: "/repo/src/factory/" }, "/repo")).toBe(
      'Grep · "rounds" src/factory/',
    );
    expect(text("Grep", { pattern: "rounds" })).toBe('Grep · "rounds"');
  });

  it("shows the edited file for Edit", () => {
    expect(text("Edit", { file_path: "/repo/src/ui/App.tsx", old_string: "a", new_string: "b" }, "/repo")).toBe(
      "Edit · src/ui/App.tsx",
    );
  });

  it("falls back to the input summary for an unknown tool, or the bare tool name", () => {
    expect(text("mcp__acme__lookup", { query: "open issues" })).toBe(
      "mcp__acme__lookup · open issues",
    );
    expect(text("Mystery", {})).toBe("Mystery");
    expect(text("Mystery", "not json")).toBe("Mystery");
  });

  it("truncates long targets with an ellipsis", () => {
    const action = formatAgentAction("Bash", { command: "x".repeat(200) });
    expect(action.target.length).toBe(AGENT_ACTION_TARGET_MAX);
    expect(action.target.endsWith("…")).toBe(true);
  });
});

describe("resultFirstLine", () => {
  it("takes the first non-empty line without markdown markers", () => {
    expect(resultFirstLine("\n## **Found** 4 entry points\n\nmore")).toBe("Found 4 entry points");
    expect(resultFirstLine(null)).toBe("");
  });
});
