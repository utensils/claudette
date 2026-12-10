import { describe, expect, it } from "vitest";

// Every source file of the review view, tests excluded.
const sources = import.meta.glob<string>(["./*.ts", "./*.tsx", "!./*.test.ts", "!./*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

describe("document review embedding", () => {
  it("embeds documents only through DocumentFrame and never builds HTML", () => {
    expect(Object.keys(sources).length).toBeGreaterThan(5);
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
        /createObjectURL/,
        /data:text\/html/i,
      ]) {
        expect(banned.test(text), `${file} matches ${banned}`).toBe(false);
      }
    }
  });
});
