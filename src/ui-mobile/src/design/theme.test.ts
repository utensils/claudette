import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { readDesktop, rootTokens } from "./desktop";

const theme = rootTokens(readFileSync(resolve(__dirname, "theme.css"), "utf8"));
const desktop = rootTokens(readDesktop("styles/theme.css"));

describe("shared tokens match the desktop theme", () => {
  const SHARED = [
    "--app-bg",
    "--surface-raised",
    "--surface-overlay",
    "--border-subtle",
    "--divider",
    "--text-primary",
    "--text-muted",
    "--text-dim",
    "--text-faint",
    "--accent-primary",
    "--status-running",
    "--status-stopped",
    "--badge-done",
    "--badge-plan",
    "--badge-ask",
    "--accent-warning",
    "--diff-added-text",
    "--diff-removed-text",
    "--pulse-step",
  ];
  it.each(SHARED)("%s", (name) => {
    expect(desktop.has(name), `${name} not in the desktop theme`).toBe(true);
    // --surface-overlay is the desktop's meter track level; the mobile name is --track.
    const mine = name === "--surface-overlay" ? theme.get("--track") : theme.get(name);
    expect(mine).toBe(desktop.get(name));
  });
});

// Contrast: WCAG 2.x relative luminance, so text on a surface is checked from
// the tokens themselves rather than by eye.
function lum(hex: string): number {
  const c = [1, 3, 5].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  const [r, g, b] = c.map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function ratio(a: string, b: string): number {
  const [hi, lo] = [lum(a), lum(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}
const hex = (name: string): string => {
  const v = theme.get(name);
  if (!v || !/^#[0-9a-f]{6}$/i.test(v)) throw new Error(`${name} is not a hex token: ${v}`);
  return v;
};

describe("text contrast on the surfaces it sits on", () => {
  // --text-dim is 4.1:1 on --surface-raised, so dim text stays off raised
  // surfaces (pills, model chips): they use --text-muted.
  const onAll = ["--app-bg", "--surface-card", "--surface-raised"];
  const onBase = ["--app-bg", "--surface-card"];
  const cases: Array<[string, string[]]> = [
    ["--text-primary", onAll],
    ["--text-muted", onAll],
    ["--text-dim", onBase],
  ];
  for (const [text, surfaces] of cases) {
    it.each(surfaces)(`${text} on %s is at least 4.5:1`, (surface) => {
      expect(ratio(hex(text), hex(surface))).toBeGreaterThanOrEqual(4.5);
    });
  }
  it("dark text on the coral primary pill is at least 4.5:1", () => {
    expect(ratio(hex("--on-accent"), hex("--accent-primary"))).toBeGreaterThanOrEqual(4.5);
  });
  it("status glyph colours are at least 3:1 on the app and card background", () => {
    for (const c of ["--status-running", "--status-stopped", "--badge-done", "--badge-plan", "--badge-ask"]) {
      expect(ratio(hex(c), hex("--app-bg"))).toBeGreaterThanOrEqual(3);
      expect(ratio(hex(c), hex("--surface-card"))).toBeGreaterThanOrEqual(3);
    }
  });
  it("--text-faint is below text contrast, so it must stay off text", () => {
    // Documents why no stylesheet may use it for type (css.test.ts enforces).
    expect(ratio(hex("--text-faint"), hex("--surface-card"))).toBeLessThan(4.5);
  });
});
