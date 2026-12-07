import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const css = readFileSync(join(__dirname, "FileTree.module.css"), "utf8");

/** Every rule block as [selector list, body]. */
function rules(): Array<[string, string]> {
  return [...css.matchAll(/([^{}]+)\{([^}]*)\}/g)].map((m) => [m[1].trim(), m[2]]);
}

describe("FileTree.module.css", () => {
  it("strikes a name through only on a deleted row", () => {
    for (const [selector, body] of rules()) {
      if (!/line-through/.test(body)) continue;
      expect(selector).toBe(".rowDeleted .name");
    }
    expect(css).toMatch(/\.rowDeleted \.name\s*{[^}]*line-through/);
  });

  it("tints only the status mark, never the name or the glyph", () => {
    for (const [selector, body] of rules()) {
      if (!/--row-status-color/.test(body) || !/(^|[;\s])color:/.test(body)) continue;
      for (const sel of selector.split(",").map((s) => s.trim())) {
        if (!sel.includes("rowStatusTinted")) continue;
        expect(sel).not.toMatch(/\.name\b|\.icon\b|\.chevron\b/);
      }
    }
  });
});
