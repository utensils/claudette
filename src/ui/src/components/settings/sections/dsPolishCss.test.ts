import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";

const COMPONENTS = join(__dirname, "..", "..");

function read(rel: string): string {
  return readFileSync(join(COMPONENTS, rel), "utf8");
}

/** Declarations of every rule whose selector is exactly `selector`. */
function ruleBodies(css: string, selector: string): string[] {
  const escaped = selector.replace(/[.*+?^${}()|[\]\\:]/g, "\\$&");
  const re = new RegExp(`(?:^|})\\s*${escaped}\\s*{([^}]*)}`, "g");
  return [...css.matchAll(re)].map((m) => m[1]);
}

describe("ghost Reset and linked-session links stay out of the accent budget", () => {
  const cases: Array<[string, string]> = [
    ["settings/SettingRow.module.css", ".reset"],
    ["settings/SettingsSearchResults.module.css", ".reset"],
    ["right-sidebar/TaskList.module.css", ".linkedSession"],
  ];
  for (const [file, selector] of cases) {
    it(`${file} ${selector} is not coral`, () => {
      const css = read(file);
      const bodies = ruleBodies(css, selector);
      expect(bodies.length).toBeGreaterThan(0);
      for (const body of bodies) expect(body).not.toMatch(/accent/);
      expect(bodies.join("\n")).toMatch(/color:\s*var\(--text-muted\)/);
      const hover = [
        ...ruleBodies(css, `${selector}:hover:not(:disabled)`),
        ...ruleBodies(css, `${selector}:hover`),
      ];
      expect(hover.join("\n")).toMatch(/color:\s*var\(--text-primary\)/);
      for (const body of hover) expect(body).not.toMatch(/accent/);
    });
  }
});

describe("pinned prompt modules use type tokens, not raw font sizes", () => {
  const dir = join(COMPONENTS, "settings", "sections");
  const files = readdirSync(dir).filter((f) => /^PinnedPrompt.*\.module\.css$/.test(f));
  it("finds the pinned prompt stylesheets", () => {
    expect(files.length).toBeGreaterThanOrEqual(4);
  });
  for (const f of files) {
    it(`${f} has no px font-size`, () => {
      const css = readFileSync(join(dir, f), "utf8");
      expect(css).not.toMatch(/font-size:\s*[\d.]+px/);
    });
  }
});

describe("composer voice error animation", () => {
  it("uses the global fadeUp keyframes and honours reduced motion", () => {
    const css = read("chat/composer/ComposerSendControls.module.css");
    expect(css).not.toMatch(/@keyframes voice-error-fade-in/);
    expect(css).toMatch(/animation:\s*global\(fadeUp\)/);
    expect(css).toMatch(/prefers-reduced-motion[\s\S]*\.voiceErrorBtn[\s\S]*animation:\s*none/);
  });
});
