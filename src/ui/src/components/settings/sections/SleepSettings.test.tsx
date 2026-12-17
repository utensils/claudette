// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";

const store: Record<string, string> = {};
const serviceMocks = vi.hoisted(() => ({
  getAppSetting: vi.fn((key: string) => Promise.resolve(store[key] ?? null)),
  setAppSetting: vi.fn((key: string, value: string) => {
    store[key] = value;
    return Promise.resolve();
  }),
}));

vi.mock("../../../services/tauri", () => serviceMocks);
vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { SleepSettings } from "./SleepSettings";

type Control = HTMLElement & { disabled: boolean; value: string };
const control = (root: HTMLElement, id: string, selector: string) =>
  root.querySelector(`[data-setting-id='${id}'] ${selector}`) as Control | null;

async function render() {
  const { container } = await renderUi(<SleepSettings />);
  await actUi(async () => {});
  return container;
}

describe("SleepSettings", () => {
  beforeEach(() => {
    for (const k of Object.keys(store)) delete store[k];
    serviceMocks.setAppSetting.mockClear();
  });
  afterEach(async () => {
    await cleanupUi();
  });

  it("renders the defaults with the dependent controls disabled while auto-sleep is off", async () => {
    const root = await render();
    const main = control(root, "auto-sleep", "[role='switch']");
    expect(main?.getAttribute("aria-checked")).toBe("false");
    expect(main?.disabled).toBe(false);
    expect(control(root, "auto-sleep", "select")?.disabled).toBe(true);
    expect(control(root, "auto-sleep", "select")?.value).toBe("30");
    expect(control(root, "auto-sleep-only-waiting", "[role='switch']")?.disabled).toBe(true);
    expect(control(root, "auto-sleep-only-waiting", "[role='switch']")?.getAttribute("aria-checked")).toBe("true");
    expect(control(root, "auto-sleep-wake-early", "select")?.disabled).toBe(true);
    expect(control(root, "auto-sleep-wake-early", "select")?.value).toBe("2");
    expect(control(root, "auto-sleep-return", "[role='switch']")?.disabled).toBe(true);
    expect(control(root, "auto-sleep-return", "[role='switch']")?.getAttribute("aria-checked")).toBe("true");
  });

  it("enables the dependent controls when auto-sleep is turned on, and saves it", async () => {
    const root = await render();
    await actUi(async () => {
      control(root, "auto-sleep", "[role='switch']")?.click();
    });
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith("auto_sleep_enabled", "true");
    expect(control(root, "auto-sleep", "select")?.disabled).toBe(false);
    expect(control(root, "auto-sleep-only-waiting", "[role='switch']")?.disabled).toBe(false);
    expect(control(root, "auto-sleep-wake-early", "select")?.disabled).toBe(false);
    expect(control(root, "auto-sleep-return", "[role='switch']")?.disabled).toBe(false);
  });

  it("reads stored values and enables the controls when auto-sleep is already on", async () => {
    store.auto_sleep_enabled = "true";
    store.auto_sleep_idle_minutes = "120";
    store.auto_sleep_wake_early_minutes = "9";
    store.auto_sleep_return_after_run = "false";
    const root = await render();
    expect(control(root, "auto-sleep", "select")?.disabled).toBe(false);
    expect(control(root, "auto-sleep", "select")?.value).toBe("120");
    expect(control(root, "auto-sleep-wake-early", "select")?.value).toBe("5");
    expect(control(root, "auto-sleep-return", "[role='switch']")?.getAttribute("aria-checked")).toBe("false");
  });
});
