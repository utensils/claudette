// Contrast floors for the refresh tokens in every built-in theme. Resolves
// each theme's custom properties from theme.css with the same cascade the
// browser applies (utils/themeCssModel.ts) and checks the WCAG ratios.

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { builtinThemeIds, contrast, evalColor, over, resolveTokens } from "./themeCssModel";

const css = readFileSync(join(__dirname, "../styles/theme.css"), "utf8");

// border-subtle and data-track are hairlines, not text. Default Dark's exact
// design values (border-subtle on surface-raised) measure 1.059:1, so the
// floor sits just under that rather than failing the reference theme.
const HAIRLINE_MIN = 1.055;

function surfaces(theme: string) {
  const env = resolveTokens(css, { theme });
  const c = (token: string) => evalColor(`var(--${token})`, env);
  const app = over(c("app-bg"), [0, 0, 0, 1]);
  const on = (token: string) => over(c(token), app);
  return {
    c,
    app,
    sidebar: on("sidebar-bg"),
    raised: on("surface-raised"),
    overlay: on("surface-overlay"),
  };
}

const ratio = (fg: ReturnType<typeof evalColor>, bg: ReturnType<typeof evalColor>) =>
  contrast(over(fg, bg), bg);

describe("refresh token contrast in every built-in theme", () => {
  const themes = builtinThemeIds(css);

  it("finds all built-in themes", () => {
    expect(themes.length).toBeGreaterThanOrEqual(13);
  });

  it.each(themes)("%s: --accent-text is at least 4.5:1 as text", (theme) => {
    const s = surfaces(theme);
    const t = s.c("accent-text");
    expect({
      app: ratio(t, s.app) >= 4.5,
      sidebar: ratio(t, s.sidebar) >= 4.5,
      raised: ratio(t, s.raised) >= 4.5,
    }, `app ${ratio(t, s.app).toFixed(2)} sidebar ${ratio(t, s.sidebar).toFixed(2)} raised ${ratio(t, s.raised).toFixed(2)}`)
      .toEqual({ app: true, sidebar: true, raised: true });
  });

  it.each(themes)("%s: --focus-ring is at least 3:1 on every surface", (theme) => {
    const s = surfaces(theme);
    const f = s.c("focus-ring");
    for (const [name, bg] of Object.entries({ app: s.app, sidebar: s.sidebar, raised: s.raised, overlay: s.overlay })) {
      expect(ratio(f, bg), `${theme} focus-ring on ${name}`).toBeGreaterThanOrEqual(3);
    }
  });

  it.each(themes)("%s: --data-base marks are at least 3:1 on app-bg", (theme) => {
    const s = surfaces(theme);
    expect(ratio(s.c("data-base"), s.app)).toBeGreaterThanOrEqual(3);
  });

  it.each(themes)("%s: --data-track and --border-subtle show on surface-raised", (theme) => {
    const s = surfaces(theme);
    expect(ratio(s.c("data-track"), s.raised), "data-track").toBeGreaterThanOrEqual(HAIRLINE_MIN);
    expect(ratio(s.c("border-subtle"), s.raised), "border-subtle").toBeGreaterThanOrEqual(HAIRLINE_MIN);
  });
});
