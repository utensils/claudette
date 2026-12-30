import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { panelOverlays, REVIEW_PAGE_MIN_WIDTH, REVIEW_PANEL_WIDTH } from "./reviewLayout";

const readCss = (file: string) =>
  readFileSync(fileURLToPath(new URL(file, import.meta.url)), "utf8");

describe("panelOverlays", () => {
  it("puts the panel beside the page only when the page keeps its minimum width", () => {
    const both = REVIEW_PAGE_MIN_WIDTH + REVIEW_PANEL_WIDTH;
    expect(panelOverlays(both)).toBe(false);
    expect(panelOverlays(both - 1)).toBe(true);
  });

  it("is beside the page until the view is measured", () => {
    expect(panelOverlays(null)).toBe(false);
  });

  it("uses the width the stylesheets do", () => {
    expect(readCss("./ReviewPanel.module.css")).toContain(`width: ${REVIEW_PANEL_WIDTH}px;`);
    expect(readCss("./Review.module.css")).toContain(`right: ${REVIEW_PANEL_WIDTH}px;`);
  });
});
