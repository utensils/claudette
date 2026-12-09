import { describe, expect, it } from "vitest";

// Every source file of the kit, tests excluded.
const sources = import.meta.glob<string>(["./*.ts", "./*.tsx", "!./*.test.ts", "!./*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

/** What the kit must not reach for: it is bundled for a sandboxed document
 *  frame that has no Tauri, no store and no i18n instance. */
const BANNED: Array<[string, RegExp]> = [
  ["services/tauri", /from\s+["'][^"']*services\/tauri/],
  ["a Tauri package", /from\s+["']@tauri-apps\//],
  ["the store", /from\s+["'][^"']*\/stores\//],
  ["the i18n singleton", /from\s+["'][^"']*\/i18n["']/],
  ["react-i18next", /from\s+["']react-i18next["']/],
  ["StreamingContext", /from\s+["'][^"']*StreamingContext/],
  ["components/chat", /from\s+["'](?:\.\.\/)+(?:components\/)?chat\//],
  ["components/shared", /from\s+["']\.\.\/shared\//],
  ["the components/ui barrel", /from\s+["']\.\.\/ui["']/],
];

describe("the block kit is host-agnostic", () => {
  it("imports nothing from the app", () => {
    expect(Object.keys(sources).length).toBeGreaterThan(10);
    for (const [file, text] of Object.entries(sources)) {
      for (const [what, pattern] of BANNED) {
        expect(pattern.test(text), `${file} imports ${what}`).toBe(false);
      }
    }
  });

  it("imports from ui only the leaf components that carry no i18n", () => {
    const allowed = new Set(["Icon", "AgentStatusGlyph", "LoadingLabelView"]);
    for (const [file, text] of Object.entries(sources)) {
      for (const m of text.matchAll(/from\s+["']\.\.\/ui\/([A-Za-z]+)["']/g)) {
        expect(allowed.has(m[1]), `${file} imports ui/${m[1]}`).toBe(true);
      }
    }
  });
});
