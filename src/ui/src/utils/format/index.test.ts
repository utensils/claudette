import { describe, expect, it } from "vitest";
import { MINUS, formatChurn, formatCost, formatCount, formatElapsedCompact } from "./index";

describe("formatCost", () => {
  it("renders zero and sub-cent amounts", () => {
    expect(formatCost(0)).toBe("$0.00");
    expect(formatCost(0.004)).toBe("<$0.01");
    expect(formatCost(0.0099)).toBe("<$0.01");
  });
  it("renders dollars and cents below 1000", () => {
    expect(formatCost(0.01)).toBe("$0.01");
    expect(formatCost(1.234)).toBe("$1.23");
    expect(formatCost(150.75)).toBe("$150.75");
    expect(formatCost(999.99)).toBe("$999.99");
  });
  it("compacts from 1000", () => {
    expect(formatCost(1000)).toBe("$1.0k");
    expect(formatCost(1234)).toBe("$1.2k");
    expect(formatCost(12_500)).toBe("$12.5k");
  });
  it("never shows $1000.00 for a value that rounds up to it", () => {
    expect(formatCost(999.996)).toBe("$1.0k");
  });
  it("treats non-finite and negative input as zero", () => {
    expect(formatCost(Number.NaN)).toBe("$0.00");
    expect(formatCost(-3)).toBe("$0.00");
  });
});

describe("formatCount", () => {
  it("renders integers below 1000 with no suffix", () => {
    expect(formatCount(0)).toBe("0");
    expect(formatCount(412)).toBe("412");
    expect(formatCount(999)).toBe("999");
  });
  it("uses one decimal below 10k", () => {
    expect(formatCount(1000)).toBe("1.0k");
    expect(formatCount(1234)).toBe("1.2k");
    expect(formatCount(9876)).toBe("9.9k");
  });
  it("drops the decimal from 10k", () => {
    expect(formatCount(10_000)).toBe("10k");
    expect(formatCount(12_400)).toBe("12k");
    expect(formatCount(199_000)).toBe("199k");
  });
  it("rounds rather than truncates and carries across units", () => {
    expect(formatCount(1299)).toBe("1.3k");
    expect(formatCount(9960)).toBe("10k");
    expect(formatCount(999_499)).toBe("999k");
    expect(formatCount(999_500)).toBe("1.0M");
    expect(formatCount(999.6)).toBe("1.0k");
  });
  it("uses M for millions", () => {
    expect(formatCount(1_000_000)).toBe("1.0M");
    expect(formatCount(1_234_000)).toBe("1.2M");
    expect(formatCount(12_000_000)).toBe("12M");
  });
});

describe("formatElapsedCompact", () => {
  it("renders seconds, minutes, then hours and minutes", () => {
    expect(formatElapsedCompact(0)).toBe("0s");
    expect(formatElapsedCompact(45)).toBe("45s");
    expect(formatElapsedCompact(60)).toBe("1m");
    expect(formatElapsedCompact(12 * 60 + 30)).toBe("12m");
    expect(formatElapsedCompact(3600)).toBe("1h 0m");
    expect(formatElapsedCompact(65 * 60)).toBe("1h 5m");
  });
  it("clamps negatives and floors fractions", () => {
    expect(formatElapsedCompact(-5)).toBe("0s");
    expect(formatElapsedCompact(59.9)).toBe("59s");
  });
});

describe("MINUS", () => {
  it("is the real minus sign", () => {
    expect(MINUS).toBe("−");
  });
});

describe("formatChurn", () => {
  it("shows zero without a sign", () => {
    expect(formatChurn(0, "added")).toBe("0");
    expect(formatChurn(0, "removed")).toBe("0");
  });
  it("signs added with + and removed with the real minus", () => {
    expect(formatChurn(12, "added")).toBe("+12");
    expect(formatChurn(1500, "added")).toBe("+1.5k");
    expect(formatChurn(4, "removed")).toBe(`${MINUS}4`);
    expect(formatChurn(4, "removed")).not.toContain("-");
  });
});
