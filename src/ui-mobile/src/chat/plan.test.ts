import { describe, expect, it } from "vitest";
import { parsePlan } from "./plan";

const PLAN = `Switch order history from offset to keyset pagination.

1. **Add a cursor type**
   \`OrderCursor { created_at, id }\` in \`src/orders/cursor.rs\`
2. Change the orders query
   - Keyset on (created_at, id)
3. Index migration
   \`CREATE INDEX CONCURRENTLY\` in \`migrations/0042_orders.sql\`
`;

describe("parsePlan", () => {
  it("reads numbered steps with their detail, and the lead-in", () => {
    const p = parsePlan(PLAN);
    expect(p.intro).toBe("Switch order history from offset to keyset pagination.");
    expect(p.steps.map((s) => s.title)).toEqual(["Add a cursor type", "Change the orders query", "Index migration"]);
    expect(p.steps[1].detail).toBe("Keyset on (created_at, id)");
  });

  it("counts distinct files and flags a migration", () => {
    const p = parsePlan(PLAN);
    expect(p.files).toBe(2);
    expect(p.migrations).toBe(1);
    expect(p.risks).toContain("migration");
  });

  it("falls back to bullets, then headings, and tolerates plain prose", () => {
    expect(parsePlan("- one\n- two").steps).toHaveLength(2);
    expect(parsePlan("## First\ntext\n## Second").steps.map((s) => s.title)).toEqual(["First", "Second"]);
    const prose = parsePlan("Just do the thing.");
    expect(prose.steps).toEqual([]);
    expect(prose.intro).toBe("Just do the thing.");
    expect(prose.risks).toEqual([]);
  });

  it("flags destructive and secret-handling plans", () => {
    expect(parsePlan("1. Run rm -rf build\n2. Rotate the API key").risks).toEqual(
      expect.arrayContaining(["destructive", "secrets"]),
    );
  });
});
