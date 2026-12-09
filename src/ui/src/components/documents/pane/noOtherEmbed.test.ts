import { describe, expect, it } from "vitest";

// Every source file of the pane, tests excluded.
const sources = import.meta.glob<string>(["./*.ts", "./*.tsx", "!./*.test.ts", "!./*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

describe("document pane embedding", () => {
  it("embeds documents only through DocumentFrame", () => {
    expect(Object.keys(sources).length).toBeGreaterThan(3);
    for (const [file, text] of Object.entries(sources)) {
      for (const banned of [
        /<iframe/i,
        /srcdoc/i,
        /dangerouslySetInnerHTML/,
        /innerHTML/,
        /<object/i,
        /<embed/i,
        /insertAdjacentHTML/,
        /DOMParser/,
      ]) {
        expect(banned.test(text), `${file} matches ${banned}`).toBe(false);
      }
    }
  });
});
