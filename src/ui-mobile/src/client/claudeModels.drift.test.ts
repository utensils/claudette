import { describe, expect, it } from "vitest";
import { readDesktop } from "../design/desktop";
import { CLAUDE_CODE_MODELS } from "./claudeModels";

describe("the Claude Code models match the desktop registry", () => {
  const registry = readDesktop("components/chat/modelRegistry.ts");

  it.each(CLAUDE_CODE_MODELS)("$id is $label there, and is not legacy", ({ id, label }) => {
    const line = registry.split("\n").find((l) => l.includes(`{ id: "${id}",`));
    expect(line, `no registry row for ${id}`).toBeDefined();
    expect(line).toContain(`label: "${label}"`);
    expect(line).toContain('group: "Claude Code"');
    expect(line).not.toContain("legacy: true");
  });

  it("lists every current Claude Code model the registry has", () => {
    const current = registry
      .split("\n")
      .filter((l) => l.includes('group: "Claude Code"') && !l.includes("legacy: true"))
      .map((l) => /id: "([^"]+)"/.exec(l)?.[1])
      .filter(Boolean);
    expect(CLAUDE_CODE_MODELS.map((m) => m.id).sort()).toEqual([...current].sort());
  });
});
