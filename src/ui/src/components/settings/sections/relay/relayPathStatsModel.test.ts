import { describe, expect, it } from "vitest";
import { PATH_LABEL_KEYS, durationParts, formatBytes } from "./relayPathStatsModel";

describe("relay path stats formatting", () => {
  it("scales bytes by powers of 1000", () => {
    expect(formatBytes(0, "en")).toBe("0\u00a0B");
    expect(formatBytes(999, "en")).toBe("999\u00a0B");
    expect(formatBytes(2_500, "en")).toBe("2.5\u00a0kB");
    expect(formatBytes(3_400_000, "en")).toBe("3.4\u00a0MB");
    expect(formatBytes(1_234_567_890, "en")).toBe("1.2\u00a0GB");
    expect(formatBytes(2_500, "fr")).toBe("2,5\u00a0ko");
  });

  it("keeps the two largest duration units", () => {
    expect(durationParts(0)).toEqual({ key: "relay_stats_duration_s", values: { s: 0 } });
    expect(durationParts(125_000)).toEqual({ key: "relay_stats_duration_ms", values: { m: 2, s: 5 } });
    expect(durationParts(7_380_000)).toEqual({ key: "relay_stats_duration_hm", values: { h: 2, m: 3 } });
    expect(durationParts(2 * 86_400_000 + 3 * 3_600_000)).toEqual({
      key: "relay_stats_duration_dh",
      values: { d: 2, h: 3 },
    });
  });

  it("names every path, iroh included", () => {
    expect(Object.keys(PATH_LABEL_KEYS)).toEqual(["pipe", "direct", "iroh"]);
  });
});
