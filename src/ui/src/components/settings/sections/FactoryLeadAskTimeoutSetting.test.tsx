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

import { FactoryLeadAskTimeoutSetting, storedLeadAskTimeoutSeconds } from "./FactoryLeadAskTimeoutSetting";

let root: Root;
let container: HTMLElement;
const input = () => container.querySelector<HTMLInputElement>("input")!;
const alert = () => container.querySelector('[role="alert"]')?.textContent ?? null;

async function mount() {
  await act(async () => {
    root.render(<FactoryLeadAskTimeoutSetting />);
  });
  await act(async () => {
    await Promise.resolve();
  });
}
async function type(value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input(), value);
    input().dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function blur() {
  await act(async () => {
    input().dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
  });
}

describe("FactoryLeadAskTimeoutSetting", () => {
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

  it("reads factory_lead_ask_timeout_seconds and shows the 300 second default when unset", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    expect(mocks.getAppSetting).toHaveBeenCalledWith("factory_lead_ask_timeout_seconds");
    expect(input().value).toBe("300");
    expect(container.textContent).toContain("Lead decision timeout");
  });

  it("accepts the 3600 second maximum", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    await type("3600");
    await blur();
    expect(mocks.setAppSetting).toHaveBeenCalledWith("factory_lead_ask_timeout_seconds", "3600");
  });

  it("saves a valid value on blur", async () => {
    mocks.getAppSetting.mockResolvedValue("120");
    await mount();
    expect(input().value).toBe("120");
    await type("90");
    await blur();
    expect(mocks.setAppSetting).toHaveBeenCalledWith("factory_lead_ask_timeout_seconds", "90");
    expect(alert()).toBeNull();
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

  it("refuses a value that is not a whole number or is over a day", async () => {
    mocks.getAppSetting.mockResolvedValue(null);
    await mount();
    for (const [value, reason] of [
      ["1.5", "whole number"],
      ["3601", "at most 3600 seconds"],
    ]) {
      await type(value);
      await blur();
      expect(alert()).toContain(reason);
      expect(input().value).toBe("300");
    }
    expect(mocks.setAppSetting).not.toHaveBeenCalled();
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

describe("lead ask timeout parsing (mirrors src/factory/member_asks.rs)", () => {
  it("reads whole numbers raised to 30, anything else as 300", () => {
    expect(storedLeadAskTimeoutSeconds("45")).toBe(45);
    expect(storedLeadAskTimeoutSeconds("5")).toBe(30);
    expect(storedLeadAskTimeoutSeconds("99999")).toBe(3600);
    expect(storedLeadAskTimeoutSeconds(" 90 ")).toBe(90);
    expect(storedLeadAskTimeoutSeconds(null)).toBe(300);
    expect(storedLeadAskTimeoutSeconds("-5")).toBe(300);
    expect(storedLeadAskTimeoutSeconds("soon")).toBe(300);
  });
});
