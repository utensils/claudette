import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

// jsdom does no layout, so the rules that keep a 375pt screen from overflowing
// at the largest text size are pinned in the CSS itself.
const css = (path: string) => readFileSync(join(__dirname, "..", path), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
const rule = (file: string, selector: string): string => {
  const m = new RegExp(`(?:^|\\})\\s*${selector.replace(".", "\\.")}\\s*\\{([^}]*)\\}`, "m").exec(css(file));
  if (!m) throw new Error(`no rule ${selector} in ${file}`);
  return m[1];
};

describe("layout at 375pt and the largest text size", () => {
  it("lets the nav bar's trailing control shrink to the bar, so the machine pill wraps its name inside the screen", () => {
    const trailing = rule("design/NavBar.module.css", ".trailing");
    expect(trailing).toMatch(/flex:\s*0 1 auto/);
    expect(trailing).toMatch(/max-width:\s*100%/);
    expect(trailing).toMatch(/min-width:\s*0/);
    expect(rule("shell/MachinePill.module.css", ".name")).toMatch(/overflow-wrap:\s*anywhere/);
  });

  it("keeps a screen without a header below the status bar with a bar of its own, not padding that scrolls away", () => {
    expect(rule("shell/Screen.module.css", ".inset")).toMatch(/height:\s*var\(--safe-top\)/);
    expect(rule("screens/PairScreen.module.css", ".intro")).not.toContain("--safe-top");
  });
});
