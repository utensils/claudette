import { describe, expect, it } from "vitest";
import { defaultOf } from "./registry";
import {
  MAX_IDLE_MINUTES,
  MAX_WAKE_EARLY_MINUTES,
  MIN_IDLE_MINUTES,
  idleOptions,
  idleUnit,
  parseStoredBool,
  parseStoredMinutes,
  wakeEarlyOptions,
} from "./sleepSettingsLogic";

describe("sleep settings defaults", () => {
  it("match src/sleep_settings.rs", () => {
    expect(defaultOf("auto_sleep_enabled")).toBe("false");
    expect(defaultOf("auto_sleep_idle_minutes")).toBe("30");
    expect(defaultOf("auto_sleep_only_when_waiting")).toBe("true");
    expect(defaultOf("auto_sleep_wake_early_minutes")).toBe("2");
    expect(defaultOf("auto_sleep_return_after_run")).toBe("true");
    expect([MIN_IDLE_MINUTES, MAX_IDLE_MINUTES, MAX_WAKE_EARLY_MINUTES]).toEqual([1, 1440, 5]);
  });
});

describe("parseStoredBool", () => {
  it("reads true and false, anything else is the default", () => {
    expect(parseStoredBool("true", false)).toBe(true);
    expect(parseStoredBool("false", true)).toBe(false);
    expect(parseStoredBool(null, true)).toBe(true);
    expect(parseStoredBool("yes", false)).toBe(false);
  });
});

describe("parseStoredMinutes", () => {
  it("clamps, and falls back on missing or unreadable values", () => {
    expect(parseStoredMinutes("45", 30, 1, 1440)).toBe(45);
    expect(parseStoredMinutes("0", 30, 1, 1440)).toBe(1);
    expect(parseStoredMinutes("99999", 30, 1, 1440)).toBe(1440);
    expect(parseStoredMinutes("9", 2, 0, 5)).toBe(5);
    expect(parseStoredMinutes("0", 2, 0, 5)).toBe(0);
    expect(parseStoredMinutes(null, 30, 1, 1440)).toBe(30);
    expect(parseStoredMinutes("soon", 30, 1, 1440)).toBe(30);
    // Same as parse_minutes in Rust: signed values parse, then clamp.
    expect(parseStoredMinutes("-3", 2, 0, 5)).toBe(0);
    expect(parseStoredMinutes("-3", 30, 1, 1440)).toBe(1);
    expect(parseStoredMinutes("+5", 30, 1, 1440)).toBe(5);
    expect(parseStoredMinutes(" 7 ", 30, 1, 1440)).toBe(7);
    expect(parseStoredMinutes("9223372036854775807", 30, 1, 1440)).toBe(1440);
    expect(parseStoredMinutes("9223372036854775808", 30, 1, 1440)).toBe(30);
    expect(parseStoredMinutes("1.5", 30, 1, 1440)).toBe(30);
  });
});

describe("options", () => {
  it("keep a stored value that is not a preset, sorted", () => {
    expect(idleOptions(30)).toContain(30);
    expect(idleOptions(45)).toEqual([5, 10, 15, 30, 45, 60, 120, 240, 480, 1440]);
    expect(wakeEarlyOptions(2)).toEqual([0, 1, 2, 3, 4, 5]);
  });
  it("show whole hours as hours", () => {
    expect(idleUnit(30)).toEqual({ unit: "minutes", count: 30 });
    expect(idleUnit(120)).toEqual({ unit: "hours", count: 2 });
    expect(idleUnit(90)).toEqual({ unit: "minutes", count: 90 });
  });
});
