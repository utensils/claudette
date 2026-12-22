import { describe, expect, it } from "vitest";
import { parseRichBlock } from "./parse";
import { isRichBlockKind } from "./types";

/** The shared cases (D15): `{ "valid": [...], "invalid": [{ "json": ..., "field": "..." }] }`.
 *  The Rust validator runs the same files. An empty directory is fine. */
interface Fixture {
  valid?: unknown[];
  invalid?: Array<{ json: unknown; field: string }>;
}

const files = import.meta.glob<Fixture>("../../../../tests/fixtures/blocks/*.json", {
  eager: true,
  import: "default",
});

const entries = Object.entries(files).map(([path, fixture]) => ({
  kind: path.slice(path.lastIndexOf("/") + 1).replace(/\.json$/, ""),
  fixture,
}));

describe("shared block fixtures", () => {
  it("name only kinds the kit knows", () => {
    for (const { kind } of entries) expect(isRichBlockKind(kind), kind).toBe(true);
  });

  for (const { kind, fixture } of entries) {
    if (!isRichBlockKind(kind)) continue;
    describe(kind, () => {
      (fixture.valid ?? []).forEach((json, i) => {
        it(`valid[${i}] parses`, () => {
          const result = parseRichBlock(kind, JSON.stringify(json));
          expect(result.ok ? "ok" : result.error).toBe("ok");
        });
      });
      (fixture.invalid ?? []).forEach((c, i) => {
        it(`invalid[${i}] fails at "${c.field}"`, () => {
          const result = parseRichBlock(kind, JSON.stringify(c.json));
          expect(result.ok).toBe(false);
          if (result.ok) return;
          expect(result.field).toBe(c.field);
        });
      });
    });
  }
});
