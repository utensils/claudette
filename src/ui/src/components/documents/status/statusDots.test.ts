import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { builtinThemeIds, evalColor, resolveTokens } from "../../../utils/themeCssModel";

const css = readFileSync(join(__dirname, "../../../styles/theme.css"), "utf8");

const lin = (c: number) => {
  const v = c / 255;
  return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
};

/** OKLab lightness of an sRGB colour (0..255 channels). */
function oklabL([r, g, b]: number[]): number {
  const R = lin(r);
  const G = lin(g);
  const B = lin(b);
  const l = Math.cbrt(0.4122214708 * R + 0.5363325363 * G + 0.0514459929 * B);
  const m = Math.cbrt(0.2119034982 * R + 0.6806995451 * G + 0.1073969566 * B);
  const s = Math.cbrt(0.0883024619 * R + 0.2817188376 * G + 0.6299787005 * B);
  return 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s;
}

const TOKENS = ["draft", "in-review", "accepted", "superseded"] as const;

describe("document status dots in every built-in theme", () => {
  for (const theme of builtinThemeIds(css)) {
    it(`${theme}: the four statuses are at least 0.1 OKLab L apart`, () => {
      const env = resolveTokens(css, { theme });
      const ls = TOKENS.map((t) => oklabL(evalColor(`var(--doc-status-${t})`, env).slice(0, 3)));
      const sorted = [...ls].sort((a, b) => a - b);
      for (let i = 1; i < sorted.length; i++) {
        expect(sorted[i] - sorted[i - 1]).toBeGreaterThanOrEqual(0.1);
      }
    });
  }
});
