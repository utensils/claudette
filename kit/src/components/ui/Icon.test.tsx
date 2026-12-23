// @vitest-environment happy-dom

import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it } from "vitest";
import { GLYPHS, ICON_NAMES, type IconName } from "./glyphs.generated";
import { Icon } from "./Icon";
import { cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

const UI_ROOT = resolve(__dirname, "../../..");
const SOURCE: Record<string, { svg: string; lucide: string[] }> = JSON.parse(
  readFileSync(resolve(__dirname, "../../../../assets/ui/glyphs.json"), "utf8"),
);

describe("Icon", () => {
  it.each(ICON_NAMES.map((n) => [n]))("renders %s on the 16 grid", async (name) => {
    const { container } = await renderUi(<Icon name={name} />);
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("viewBox")).toBe("0 0 16 16");
    expect(svg.getAttribute("data-icon")).toBe(name);
    expect(svg.children.length).toBe(GLYPHS[name].length);
    expect(svg.children.length).toBeGreaterThan(0);
  });

  it("defaults to a decorative 16px currentColor stroke glyph", async () => {
    const { container } = await renderUi(<Icon name="search" />);
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("width")).toBe("16");
    expect(svg.getAttribute("height")).toBe("16");
    expect(svg.getAttribute("aria-hidden")).toBe("true");
    expect(svg.getAttribute("role")).toBeNull();
    expect(svg.getAttribute("fill")).toBe("none");
    expect(svg.getAttribute("stroke")).toBe("currentColor");
    expect(svg.getAttribute("stroke-width")).toBe("1.5");
    expect(svg.getAttribute("stroke-linecap")).toBe("square");
    expect(svg.getAttribute("stroke-linejoin")).toBe("miter");
  });

  it("takes a size, a label, a className and a style", async () => {
    const { container } = await renderUi(
      <Icon name="close" size={12} label="Remove" className="extra" style={{ opacity: 0.5 }} />,
    );
    const svg = container.querySelector("svg")!;
    expect(svg.getAttribute("width")).toBe("12");
    expect(svg.getAttribute("role")).toBe("img");
    expect(svg.getAttribute("aria-label")).toBe("Remove");
    expect(svg.getAttribute("aria-hidden")).toBeNull();
    expect(svg.classList.contains("extra")).toBe(true);
    expect(svg.style.opacity).toBe("0.5");
  });

  it("fills pixel nodes and leaves outlines unfilled", async () => {
    const { container } = await renderUi(<Icon name="adjust" />);
    const rects = [...container.querySelectorAll("rect")];
    expect(rects.length).toBe(2);
    for (const r of rects) expect(r.getAttribute("fill")).toBeNull();

    const { container: more } = await renderUi(<Icon name="more" />);
    const nodes = [...more.querySelectorAll("rect")];
    expect(nodes.length).toBe(3);
    for (const r of nodes) {
      expect(r.getAttribute("fill")).toBe("currentColor");
      expect(r.getAttribute("stroke")).toBe("none");
    }
  });
});

describe("glyph data", () => {
  it("the generated map matches glyphs.json name for name", () => {
    expect([...ICON_NAMES].sort()).toEqual(Object.keys(SOURCE).sort());
    for (const name of ICON_NAMES) {
      const elements = SOURCE[name].svg.match(/<(path|rect)\b/g) ?? [];
      expect(GLYPHS[name].length, name).toBe(elements.length);
    }
  });

  it("the committed generated module is up to date", () => {
    expect(() =>
      execFileSync(process.execPath, [resolve(UI_ROOT, "scripts/gen-glyphs.mjs"), "--check"], {
        stdio: "pipe",
      }),
    ).not.toThrow();
  });

  it.each(Object.keys(SOURCE).map((n) => [n]))("%s follows the drawing rules", (name) => {
    const svg = SOURCE[name].svg;
    // Octagons and pixels only: no circles, ellipses or other shapes.
    expect(svg).not.toMatch(/<(circle|ellipse|polygon|polyline|line|use|g)\b/);
    for (const [, d] of svg.matchAll(/\bd="([^"]*)"/g)) {
      // No arcs or curves: only M/L/H/V/Z moves.
      expect(d, `${name}: ${d}`).not.toMatch(/[aAcCqQsStT]/);
    }
    // Everything stays inside the 16 grid.
    for (const node of GLYPHS[name as IconName]) {
      if ("d" in node) {
        for (const n of node.d.match(/-?\d*\.?\d+/g) ?? []) {
          expect(Math.abs(Number(n)), `${name}: ${node.d}`).toBeLessThanOrEqual(16);
        }
      } else {
        expect(node.x + node.w, name).toBeLessThanOrEqual(16);
        expect(node.y + node.h, name).toBeLessThanOrEqual(16);
      }
    }
  });

  it("names describe the job in kebab-case", () => {
    for (const name of ICON_NAMES) expect(name).toMatch(/^[a-z][a-z0-9]*(-[a-z0-9]+)*$/);
  });
});
