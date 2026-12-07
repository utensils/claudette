import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = join(__dirname, "..", "..");

function readCss(rel: string): string {
  return readFileSync(join(SRC, rel), "utf8");
}

function ruleBody(css: string, selector: string): string {
  const esc = selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const match = css.match(new RegExp(`(?:^|\\n)${esc}\\s*{([^}]*)}`));
  if (!match) throw new Error(`selector ${selector} not found`);
  return match[1];
}

describe("chrome accent budget (coral is not selection)", () => {
  it("selected chips are neutral, not coral", () => {
    const css = readCss("components/ui/Chip.module.css");
    const body = css.match(/\.on,\s*\.on:hover:not\(:disabled\)\s*{([^}]*)}/)?.[1] ?? "";
    expect(body).toContain("color: var(--text-primary)");
    expect(body).not.toMatch(/accent|selected-bg/);
  });

  it("panel toggles are never coral when on", () => {
    const css = readCss("components/shared/PanelToggles.module.css");
    const body = ruleBody(css, ".toggle.active");
    expect(body).toContain("color: var(--text-primary)");
    expect(css).not.toMatch(/accent/);
  });

  // Terminal tabs moved from the bottom panel into the workspace tab strip
  // and share its tab chrome; their background-task status is a caption.
  it("terminal tab status in the strip is a muted caption, never coral", () => {
    const css = readCss("components/chat/SessionTabs.module.css");
    const body = ruleBody(css, ".terminalStatus");
    expect(body).toContain("color: var(--text-muted)");
    expect(body).not.toMatch(/accent/);
  });

  it("settings iconBtn rests without a coral wash", () => {
    const css = readCss("components/settings/Settings.module.css");
    const body = ruleBody(css, ".iconBtn");
    expect(body).toContain("background: transparent");
    expect(body).toContain("border: 1px solid var(--border-subtle)");
    expect(body).not.toMatch(/selected-bg|accent/);
  });
});
