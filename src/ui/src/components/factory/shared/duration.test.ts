import { describe, expect, it } from "vitest";
import i18n from "../../../i18n";
import { formatDuration } from "./duration";

const t = i18n.getFixedT("en", "factory");
const min = 60_000;

describe("formatDuration", () => {
  it("formats seconds, minutes, and hours with minutes", () => {
    expect(formatDuration(45_000, t, "en")).toBe("45 s");
    expect(formatDuration(18 * min, t, "en")).toBe("18 min");
    expect(formatDuration(130 * min, t, "en")).toBe("2 h 10 min");
  });
  it("stays in hours past a day unless days are asked for", () => {
    expect(formatDuration(30 * 60 * min + 5 * min, t, "en")).toBe("30 h 5 min");
    expect(formatDuration(48 * 60 * min, t, "en", { days: true })).toBe("2 days");
    expect(formatDuration(23 * 60 * min, t, "en", { days: true })).toBe("23 h 0 min");
  });
});
