// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({ getAppSetting: vi.fn(), setAppSetting: vi.fn() }));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import {
  FactorySilenceSetting,
  parseSilenceSeconds,
  storedSilenceSeconds,
} from "./FactorySilenceSetting";

let root: Root;
let container: HTMLElement;
const input = () => container.querySelector<HTMLInputElement>("input")!;
const alert = () => container.querySelector('[role="alert"]')?.textContent ?? null;

async function mount() {
  await act(async () => {
    root.render(<FactorySilenceSetting />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}

async function type(value: string) {
  const el = input();
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(el, value);
    el.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function blur() {
  await act(async () => {
    input().dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
}

describe("FactorySilenceSetting", () => {
  beforeEach(() => {
    mocks.getAppSetting.mockReset();
    mocks.setAppSetting.mockReset().mockResolvedValue(undefined);
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("shows the default of 600 seconds when nothing is saved", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    expect(mocks.getAppSetting).toHaveBeenCalledWith("factory_silence_threshold_seconds");
    expect(input().value).toBe("600");
  });

  it("loads the saved value", async () => {
    mocks.getAppSetting.mockResolvedValue("900");
    await mount();
    expect(input().value).toBe("900");
  });

  it("saves a valid value on blur and keeps it after a reload", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    await type("120");
    await blur();
    expect(mocks.setAppSetting).toHaveBeenCalledWith("factory_silence_threshold_seconds", "120");
    expect(alert()).toBeNull();

    act(() => root.unmount());
    root = createRoot(container);
    mocks.getAppSetting.mockResolvedValue("120");
    await mount();
    expect(input().value).toBe("120");
  });

  it("refuses a value under the 30 second minimum, says why, and keeps the saved one", async () => {
    mocks.getAppSetting.mockResolvedValue("300");
    await mount();
    await type("10");
    await blur();
    expect(mocks.setAppSetting).not.toHaveBeenCalled();
    expect(alert()).toContain("at least 30 seconds");
    expect(input().value).toBe("300");
  });

  it("refuses a value over one day and a huge one Rust could not parse", async () => {
    mocks.getAppSetting.mockResolvedValue("300");
    await mount();
    for (const [value, reason] of [
      ["86401", "at most 86400 seconds"],
      ["99999999999999999999", "whole number"],
    ]) {
      await type(value);
      await blur();
      expect(alert()).toContain(reason);
      expect(input().value).toBe("300");
    }
    expect(mocks.setAppSetting).not.toHaveBeenCalled();
    await type("86400");
    await blur();
    expect(mocks.setAppSetting).toHaveBeenCalledWith("factory_silence_threshold_seconds", "86400");
  });

  it("refuses something that is not a whole number of seconds", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    await type("1.5");
    await blur();
    expect(mocks.setAppSetting).not.toHaveBeenCalled();
    expect(alert()).toContain("whole number");
    expect(input().value).toBe("600");
  });

  it("restores the saved value and says so when saving fails", async () => {
    mocks.getAppSetting.mockResolvedValue("300");
    mocks.setAppSetting.mockRejectedValue("disk full");
    await mount();
    await type("200");
    await blur();
    expect(alert()).toContain("disk full");
    expect(input().value).toBe("300");
  });
});

describe("silence threshold parsing (mirrors src/factory/stall.rs)", () => {
  it("reads the stored value like the backend: whole numbers raised to 30, else 600", () => {
    expect(storedSilenceSeconds(null)).toBe(600);
    expect(storedSilenceSeconds("abc")).toBe(600);
    expect(storedSilenceSeconds("1.5")).toBe(600);
    expect(storedSilenceSeconds("5")).toBe(30);
    expect(storedSilenceSeconds(" 45 ")).toBe(45);
  });

  it("accepts only digits when typing", () => {
    expect(parseSilenceSeconds(" 60 ")).toBe(60);
    expect(parseSilenceSeconds("-5")).toBeNull();
    expect(parseSilenceSeconds("")).toBeNull();
    expect(parseSilenceSeconds("99999999999999999999")).toBeNull();
  });
});
