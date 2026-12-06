import { describe, expect, it } from "vitest";
import type { UsageBucket } from "../../types/usage";
import {
  oldestReadingMs,
  USAGE_STALE_MS,
  isUsageStale,
  percentLeft,
  readingAge,
  tightestBucket,
  tightestReadings,
  usageLeftBand,
} from "./usageLeft";

function bucket(key: string, utilization: number, is_bounded = true): UsageBucket {
  return {
    key,
    label: key,
    utilization,
    primary_text: "",
    secondary_text: null,
    is_bounded,
    exhausted: utilization >= 1,
  };
}

describe("percentLeft", () => {
  it("inverts utilization and clamps to 0..100", () => {
    expect(percentLeft(bucket("a", 0.38))).toBe(62);
    expect(percentLeft(bucket("a", 1.4))).toBe(0);
    expect(percentLeft(bucket("a", -0.2))).toBe(100);
  });
});

describe("usageLeftBand", () => {
  it("matches the composer meter's 60% / 85% used thresholds", () => {
    expect(usageLeftBand(41)).toBe("ok");
    expect(usageLeftBand(40)).toBe("warn");
    expect(usageLeftBand(16)).toBe("warn");
    expect(usageLeftBand(15)).toBe("stop");
    expect(usageLeftBand(0)).toBe("stop");
  });
});

describe("tightestBucket", () => {
  it("picks the bounded window with the least left", () => {
    const b = [bucket("session", 0.38), bucket("week", 0.82), bucket("opus", 0.59)];
    expect(tightestBucket(b)?.key).toBe("week");
  });

  it("ignores unbounded windows and keeps provider order on ties", () => {
    const b = [bucket("tokens", 5, false), bucket("first", 0.5), bucket("second", 0.5)];
    expect(tightestBucket(b)?.key).toBe("first");
  });

  it("returns null when nothing is bounded", () => {
    expect(tightestBucket([bucket("tokens", 0, false)])).toBeNull();
    expect(tightestBucket([])).toBeNull();
  });
});

describe("isUsageStale", () => {
  it("flags readings older than an hour", () => {
    const now = 10 * USAGE_STALE_MS;
    expect(isUsageStale(now - USAGE_STALE_MS - 1, now)).toBe(true);
    expect(isUsageStale(now - 60_000, now)).toBe(false);
  });

  it("never flags a reading with no timestamp", () => {
    expect(isUsageStale(0, Date.now())).toBe(false);
  });
});

describe("readingAge", () => {
  const now = 1_000_000_000_000;
  it("coarsens to now, minutes, hours and days", () => {
    expect(readingAge(now - 30_000, now)).toEqual({ unit: "now" });
    expect(readingAge(now - 4 * 60_000, now)).toEqual({ unit: "minutes", n: 4 });
    expect(readingAge(now - 2 * 3_600_000, now)).toEqual({ unit: "hours", n: 2 });
    expect(readingAge(now - 3 * 86_400_000, now)).toEqual({ unit: "days", n: 3 });
  });
});

describe("tightestReadings", () => {
  it("keeps display order and skips providers without a bounded reading", () => {
    const readings = tightestReadings(["claude", "codex", "antigravity"], {
      claude: [bucket("session", 0.38), bucket("week", 0.82)],
      codex: [bucket("tokens", 3, false)],
    });
    expect(readings).toEqual([{ provider: "claude", label: "week", pctLeft: 18 }]);
  });
});

describe("oldestReadingMs", () => {
  it("picks the oldest set reading", () => {
    expect(oldestReadingMs([3_000, 1_000, 2_000])).toBe(1_000);
  });

  it("ignores unset readings and returns null when none are set", () => {
    expect(oldestReadingMs([0, 5_000])).toBe(5_000);
    expect(oldestReadingMs([0])).toBeNull();
    expect(oldestReadingMs([])).toBeNull();
  });
});
