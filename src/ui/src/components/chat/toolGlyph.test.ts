import { describe, expect, it } from "vitest";
import { ICON_NAMES } from "../ui/glyphs.generated";
import { toolGlyphName } from "./toolGlyph";

describe("toolGlyphName", () => {
  it("groups tools by what they do", () => {
    expect(toolGlyphName("Read")).toBe("file-text");
    expect(toolGlyphName("Grep")).toBe("search");
    expect(toolGlyphName("Glob")).toBe("search");
    expect(toolGlyphName("Edit")).toBe("file-edit");
    expect(toolGlyphName("apply_patch")).toBe("file-edit");
    expect(toolGlyphName("Write")).toBe("file-new");
    expect(toolGlyphName("Bash")).toBe("terminal");
    expect(toolGlyphName("shell")).toBe("terminal");
    expect(toolGlyphName("WebFetch")).toBe("web");
    expect(toolGlyphName("Agent")).toBe("sub-agent");
    expect(toolGlyphName("Skill")).toBe("skill");
    expect(toolGlyphName("AskUserQuestion")).toBe("help");
  });

  it("gives MCP tools the connector and unknown tools the generic glyph", () => {
    expect(toolGlyphName("mcp__linear__get_issue")).toBe("connector");
    expect(toolGlyphName("SomeNewTool")).toBe("tools");
  });

  it("only names glyphs that exist", () => {
    const names = new Set<string>(ICON_NAMES);
    for (const tool of ["Read", "Grep", "Edit", "Write", "Bash", "WebSearch", "Agent", "Skill", "Workflow", "TodoWrite", "AskUserQuestion", "ExitPlanMode", "x"]) {
      expect(names.has(toolGlyphName(tool))).toBe(true);
    }
  });
});
