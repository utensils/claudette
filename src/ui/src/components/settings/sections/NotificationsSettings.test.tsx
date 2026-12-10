// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { useAppStore } from "../../../stores/useAppStore";

const settingsStore: Record<string, string> = {};
const serviceMocks = vi.hoisted(() => ({
  getAppSetting: vi.fn((key: string) => Promise.resolve(settingsStore[key] ?? null)),
  setAppSetting: vi.fn((key: string, value: string) => {
    settingsStore[key] = value;
    return Promise.resolve();
  }),
  listNotificationSounds: vi.fn(() => Promise.resolve(["Default", "None"])),
  playNotificationSound: vi.fn(() => Promise.resolve()),
  runNotificationCommand: vi.fn(() => Promise.resolve()),
  cespListInstalled: vi.fn(() => Promise.resolve([])),
  cespPreviewSound: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../../services/tauri", () => serviceMocks);

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { NotificationsSettings } from "./NotificationsSettings";

describe("NotificationsSettings — factory subagent notifications toggle", () => {
  beforeEach(() => {
    for (const k of Object.keys(settingsStore)) delete settingsStore[k];
    serviceMocks.getAppSetting.mockClear();
    serviceMocks.setAppSetting.mockClear();
    useAppStore.setState({ factorySubagentNotifications: false });
  });

  afterEach(async () => {
    await cleanupUi();
  });

  it("defaults off and persists + syncs store when toggled on and off", async () => {
    const { container } = await renderUi(<NotificationsSettings />);

    const row = container.querySelector(
      "[data-setting-id='factory-subagent-notifications']",
    );
    expect(row).not.toBeNull();
    const toggle = row?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(toggle).not.toBeNull();
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(useAppStore.getState().factorySubagentNotifications).toBe(false);

    await actUi(async () => {
      toggle?.click();
    });
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
      "factory_subagent_notifications",
      "true",
    );
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(useAppStore.getState().factorySubagentNotifications).toBe(true);

    await actUi(async () => {
      toggle?.click();
    });
    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
      "factory_subagent_notifications",
      "false",
    );
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(useAppStore.getState().factorySubagentNotifications).toBe(false);
  });

  it("hydrates enabled state from persisted setting", async () => {
    settingsStore["factory_subagent_notifications"] = "true";
    const { container } = await renderUi(<NotificationsSettings />);

    const row = container.querySelector(
      "[data-setting-id='factory-subagent-notifications']",
    );
    const toggle = row?.querySelector<HTMLButtonElement>("button[role='switch']");
    expect(toggle?.getAttribute("aria-checked")).toBe("true");
    expect(useAppStore.getState().factorySubagentNotifications).toBe(true);
  });
});
