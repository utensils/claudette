import { describe, expect, it } from "vitest";
import { GLYPH_CELLS, RING_ORDER } from "./StatusGlyph";
import { readDesktop } from "./desktop";

/** Parse `[0, 1, 2]` style number lists out of the desktop source. */
function numbers(list: string): number[] {
  return Array.from(list.matchAll(/\d+/g), (m) => Number(m[0]));
}

describe("pixel glyph data matches the desktop's AgentStatus", () => {
  const source = readDesktop("components/ui/AgentStatusGlyph.tsx");

  it("has the same ring order", () => {
    const m = /export const RING_ORDER[^=]*=\s*\[([^\]]*)\]/.exec(source);
    expect(m, "RING_ORDER not found in AgentStatusGlyph.tsx").not.toBeNull();
    expect([...RING_ORDER]).toEqual(numbers(m![1]));
  });

  it("has the same lit cells for every state", () => {
    const block = /export const GLYPH_CELLS[^=]*=\s*\{([\s\S]*?)\n\};/.exec(source);
    expect(block, "GLYPH_CELLS not found in AgentStatusGlyph.tsx").not.toBeNull();
    const desktop: Record<string, number[]> = {};
    for (const m of block![1].matchAll(/"?([a-z-]+)"?\s*:\s*\[([^\]]*)\]/g)) {
      desktop[m[1]] = numbers(m[2]);
    }
    const mobile = Object.fromEntries(Object.entries(GLYPH_CELLS).map(([k, v]) => [k, [...v]]));
    expect(mobile).toEqual(desktop);
    expect(Object.keys(desktop)).toHaveLength(7);
  });
});
