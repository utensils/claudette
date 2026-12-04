// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const appStore = vi.hoisted(() => ({
  claudetteMcpEnabled: false,
  setClaudetteMcpEnabled: vi.fn((next: boolean) => {
    appStore.claudetteMcpEnabled = next;
  }),
}));

const serviceMocks = vi.hoisted(() => ({
  setAppSetting: vi.fn(() => Promise.resolve()),
}));

vi.mock("../../../stores/useAppStore", () => ({
  useAppStore: <T,>(selector: (state: typeof appStore) => T): T =>
    selector(appStore),
}));

vi.mock("../../../services/tauri", () => ({
  setAppSetting: serviceMocks.setAppSetting,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

import { ExperimentalSettings } from "./ExperimentalSettings";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean })
  .IS_REACT_ACT_ENVIRONMENT = true;

const mountedRoots: Root[] = [];
const mountedContainers: HTMLElement[] = [];

async function renderSettings(): Promise<HTMLElement> {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  mountedRoots.push(root);
  mountedContainers.push(container);
  await act(async () => {
    root.render(<ExperimentalSettings />);
  });
  return container;
}

beforeEach(() => {
  appStore.claudetteMcpEnabled = false;
  appStore.setClaudetteMcpEnabled.mockClear();
  serviceMocks.setAppSetting.mockClear();
  serviceMocks.setAppSetting.mockResolvedValue(undefined);
});

afterEach(async () => {
  for (const root of mountedRoots.splice(0).reverse()) {
    await act(async () => {
      root.unmount();
    });
  }
  for (const container of mountedContainers.splice(0)) {
    container.remove();
  }
});

describe("ExperimentalSettings", () => {
  it("renders only the Claudette MCP toggle (usage graduated out of Experimental)", async () => {
    const container = await renderSettings();
    const labels = Array.from(
      container.querySelectorAll('[role="switch"]'),
    ).map((s) => s.getAttribute("aria-label"));

    expect(labels).toEqual(["experimental_claudette_mcp_aria"]);
  });

  it("persists the Claudette MCP toggle", async () => {
    const container = await renderSettings();
    const toggle = container.querySelector(
      'button[aria-label="experimental_claudette_mcp_aria"]',
    ) as HTMLButtonElement;

    await act(async () => {
      toggle.click();
      await Promise.resolve();
    });

    expect(serviceMocks.setAppSetting).toHaveBeenCalledWith(
      "claudette_mcp_enabled",
      "true",
    );
  });
});
