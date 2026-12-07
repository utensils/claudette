import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const CSS_PATH = join(__dirname, "metrics.module.css");
// The stats strip renders the shared StatTile primitive; its overflow
// guarantees are checked here because the strip depends on them.
const STAT_TILE_CSS_PATH = join(__dirname, "..", "ui", "StatTile.module.css");
const DASHBOARD_VIEW_CSS_PATH = join(__dirname, "..", "dashboard", "DashboardView.module.css");

function readCss(path: string = CSS_PATH): string {
  return readFileSync(path, "utf8");
}

function ruleBody(css: string, selector: string): string {
  const re = new RegExp(
    `${selector.replace(/[.*+?^${}()|[\\]\\\\]/g, "\\$&")}\\s*{([^}]*)}`,
  );
  const match = css.match(re);
  if (!match) throw new Error(`selector ${selector} not found in CSS`);
  return match[1];
}

describe("metrics.module.css invariants", () => {
  it("packs the stats strip with auto-fit so it steps down with the dashboard width", () => {
    const body = ruleBody(readCss(), ".statsStrip");
    expect(body).toMatch(
      /grid-template-columns:\s*repeat\(\s*auto-fit\s*,\s*minmax\(\s*170px\s*,\s*1fr\s*\)\s*\)/,
    );
  });

  it("packs the analytics grid with auto-fit so panels step 2 → 1 as the view narrows", () => {
    const body = ruleBody(readCss(), ".analyticsGrid");
    expect(body).toMatch(
      /grid-template-columns:\s*repeat\(\s*auto-fit\s*,\s*minmax\(\s*360px\s*,\s*1fr\s*\)\s*\)/,
    );
  });

  it("lets each stat tile shrink inside the strip", () => {
    const body = ruleBody(readCss(STAT_TILE_CSS_PATH), ".tile");
    expect(body).toMatch(/min-width:\s*0/);
  });

  it("ellipsizes tile values instead of overflowing the tile at the auto-fit floor", () => {
    const body = ruleBody(readCss(STAT_TILE_CSS_PATH), ".metric");
    expect(body).toMatch(/white-space:\s*nowrap/);
    expect(body).toMatch(/text-overflow:\s*ellipsis/);
    expect(body).toMatch(/font-variant-numeric:\s*tabular-nums/);
  });

  it("ellipsizes tile context text instead of wrapping into the chart area", () => {
    const body = ruleBody(readCss(STAT_TILE_CSS_PATH), ".context");
    expect(body).toMatch(/white-space:\s*nowrap/);
    expect(body).toMatch(/text-overflow:\s*ellipsis/);
  });

  it("draws chart marks in the neutral data token and one highlight", () => {
    const css = readCss();
    expect(ruleBody(css, ".mark")).toMatch(/stroke:\s*var\(--data-base\)/);
    expect(ruleBody(css, ".markHighlight")).toMatch(/fill:\s*var\(--data-highlight\)/);
    expect(ruleBody(css, ".heatToday")).toMatch(/fill:\s*var\(--data-highlight\)/);
    expect(ruleBody(css, ".progressFill")).toMatch(/background:\s*var\(--data-base\)/);
    expect(ruleBody(css, ".progressTrack")).toMatch(/background:\s*var\(--data-track\)/);
  });

  it("colours churn with the diff tokens", () => {
    const css = readCss();
    expect(ruleBody(css, ".churnAdd")).toMatch(/var\(--diff-added-text\)/);
    expect(ruleBody(css, ".churnDel")).toMatch(/var\(--diff-removed-text\)/);
    expect(ruleBody(css, ".microAdd")).toMatch(/var\(--diff-added-text\)/);
    expect(ruleBody(css, ".microDel")).toMatch(/var\(--diff-removed-text\)/);
  });

  it("keeps six tiles as two columns in a narrow window and wraps tile context", () => {
    const css = readCss();
    expect(css).toMatch(
      /@media \(max-width:\s*800px\)\s*{\s*\.statsStrip\s*{[^}]*repeat\(\s*2\s*,/,
    );
    expect(ruleBody(css, ".tileContext")).toMatch(/white-space:\s*normal/);
  });

  it("keeps coral, uppercase labels and local keyframes out of the metrics", () => {
    const css = readCss();
    expect(css).not.toMatch(/--accent-primary/);
    expect(css).not.toMatch(/text-transform:\s*uppercase/);
    expect(css).not.toMatch(/@keyframes/);
  });
});

describe("DashboardView.module.css invariants", () => {
  it("lays cards out in an auto-fill grid", () => {
    const body = ruleBody(readCss(DASHBOARD_VIEW_CSS_PATH), ".grid");
    expect(body).toMatch(
      /grid-template-columns:\s*repeat\(\s*auto-fill\s*,\s*minmax\(\s*280px\s*,\s*1fr\s*\)\s*\)/,
    );
  });

  it("gives cards no coloured border; state shows in the glyph and the state word", () => {
    const body = ruleBody(readCss(DASHBOARD_VIEW_CSS_PATH), ".card");
    expect(body).not.toMatch(/border/);
    expect(body).toMatch(/animation:\s*global\(fadeUp\)/);
  });

  it("keeps coral to the running state word only", () => {
    const css = readCss(DASHBOARD_VIEW_CSS_PATH);
    expect(css).not.toMatch(/--accent-primary/);
    const accentUses = css.match(/var\(--accent-text\)/g) ?? [];
    expect(accentUses).toHaveLength(1);
    expect(ruleBody(css, ".stateRunning")).toMatch(/var\(--accent-text\)/);
  });

  it("uses mono tabular numbers for counts and costs", () => {
    const css = readCss(DASHBOARD_VIEW_CSS_PATH);
    for (const sel of [".sectionCount", ".cardFooter"]) {
      const body = ruleBody(css, sel);
      expect(body).toMatch(/font-family:\s*var\(--font-mono\)/);
      expect(body).toMatch(/font-variant-numeric:\s*tabular-nums/);
    }
  });

  it("has no uppercase labels or local keyframes", () => {
    const css = readCss(DASHBOARD_VIEW_CSS_PATH);
    expect(css).not.toMatch(/text-transform:\s*uppercase/);
    expect(css).not.toMatch(/@keyframes/);
  });
});
