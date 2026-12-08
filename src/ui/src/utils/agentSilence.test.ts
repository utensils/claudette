import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import i18n from "../i18n";
import {
  AGENT_QUIET_THRESHOLD_MS,
  agentRecency,
  formatAge,
  latestTimestamp,
} from "./agentSilence";

const NOW = Date.parse("2026-12-07T20:00:00Z");
const ago = (ms: number) => new Date(NOW - ms).toISOString();

describe("formatAge", () => {
  it("counts seconds exactly up to two minutes, then minutes and hours", () => {
    expect(formatAge(0)).toBe("0s");
    expect(formatAge(4_200)).toBe("4s");
    expect(formatAge(74_000)).toBe("74s");
    expect(formatAge(119_999)).toBe("119s");
    expect(formatAge(120_000)).toBe("2m");
    expect(formatAge(65 * 60_000)).toBe("1h 5m");
    expect(formatAge(72 * 3_600_000)).toBe("3d");
    expect(formatAge(-5)).toBe("0s");
  });
});

describe("agentRecency", () => {
  it("reads 'now' within two seconds and 'Ns ago' after", () => {
    expect(agentRecency(ago(500), NOW, true)).toEqual({ kind: "now" });
    expect(agentRecency(ago(4_000), NOW, true)).toEqual({ kind: "ago", age: "4s" });
  });

  it("turns quiet only for a running agent past the threshold", () => {
    expect(agentRecency(ago(AGENT_QUIET_THRESHOLD_MS), NOW, true)).toEqual({
      kind: "ago",
      age: "60s",
    });
    expect(agentRecency(ago(74_000), NOW, true)).toEqual({ kind: "quiet", age: "74s" });
    expect(agentRecency(ago(74_000), NOW, false)).toEqual({ kind: "ago", age: "74s" });
  });

  it("honours a custom threshold", () => {
    expect(agentRecency(ago(11_000), NOW, true, 10_000)).toEqual({ kind: "quiet", age: "11s" });
  });

  it("has nothing to say without a parseable time", () => {
    expect(agentRecency(null, NOW, true)).toEqual({ kind: "none" });
    expect(agentRecency("not a date", NOW, true)).toEqual({ kind: "none" });
  });

  it("renders through the chat strings", () => {
    const t = i18n.getFixedT("en", "chat");
    expect(t("agent_time_now")).toBe("now");
    expect(t("agent_time_ago", { age: "4s" })).toBe("4s ago");
    expect(t("agent_quiet", { age: "74s" })).toBe("quiet 74s");
  });
});

describe("latestTimestamp", () => {
  it("picks the newest parseable value", () => {
    expect(latestTimestamp(ago(5_000), null, ago(1_000), "bad")).toBe(NOW - 1_000);
    expect(latestTimestamp(undefined, "")).toBeNull();
  });
});

describe("quiet threshold", () => {
  it("matches the Rust constant stall detection reads", () => {
    const rust = readFileSync(join(__dirname, "../../../agent/subagent_model.rs"), "utf-8");
    const match = /pub const AGENT_QUIET_THRESHOLD_SECS: u64 = (\d+);/.exec(rust);
    expect(match).not.toBeNull();
    expect(Number(match?.[1]) * 1000).toBe(AGENT_QUIET_THRESHOLD_MS);
  });
});
