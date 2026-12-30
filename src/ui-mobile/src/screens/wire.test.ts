import { describe, expect, it } from "vitest";
import { decodeUsageSummary } from "./wire";

const range = (extra: Record<string, unknown> = {}) => ({
  cost_usd: 3,
  sessions: 1,
  success_rate: 1,
  input_tokens: 1,
  output_tokens: 1,
  cache_hit_rate: 0,
  ...extra,
});

describe("decodeUsageSummary by_model", () => {
  it("is null for a host that sends no by_model", () => {
    expect(decodeUsageSummary({ today: range(), "30d": range() })?.today.by_model).toBeNull();
  });

  it("keeps unknown model ids and the no-model row, ignores unknown fields, and drops rows without a cost", () => {
    const by_model = [
      { model: "a-model-from-next-year", cost_usd: 2, harness: "future" },
      { model: null, cost_usd: 1 },
      { model: "no-cost" },
      "garbage",
    ];
    expect(decodeUsageSummary({ today: range({ by_model }), "30d": range() })?.today.by_model).toEqual([
      { model: "a-model-from-next-year", cost_usd: 2 },
      { model: null, cost_usd: 1 },
    ]);
  });
});
