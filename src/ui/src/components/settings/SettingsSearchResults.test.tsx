// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import en from "../../locales/en/settings.json";

const dict = en as Record<string, string>;

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, values?: Record<string, unknown>) => {
      let text = dict[key] ?? key;
      for (const [k, v] of Object.entries(values ?? {})) text = text.replace(`{{${k}}}`, String(v));
      return text;
    },
  }),
}));

import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { searchRegistry } from "./registry";
import { SettingsSearchResults } from "./SettingsSearchResults";

const t = (key: string) => dict[key] ?? key;

afterEach(async () => {
  await cleanupUi();
});

describe("SettingsSearchResults", () => {
  it("groups hits by path and shows label, description and value", async () => {
    const groups = searchRegistry("font size", { ui_font_size: "15" }, t);
    const { container } = await renderUi(
      <SettingsSearchResults groups={groups} onOpen={() => undefined} onReset={() => undefined} modifiedOnly={false} />,
    );
    expect(container.textContent).toContain("Interface › Appearance");
    expect(container.textContent).toContain("UI font size");
    expect(container.textContent).toContain("15 px");
    expect(container.querySelector("[role='status']")?.textContent).toMatch(/2 settings in 1 sections/);
  });

  it("opens the section with the setting to highlight", async () => {
    const onOpen = vi.fn();
    const groups = searchRegistry("minimap", {}, t);
    const { container } = await renderUi(
      <SettingsSearchResults groups={groups} onOpen={onOpen} onReset={() => undefined} modifiedOnly={false} />,
    );
    const row = Array.from(container.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("Show minimap"),
    );
    await actUi(() => row?.click());
    expect(onOpen).toHaveBeenCalledWith("editor", "editor-minimap");
  });

  it("offers Reset only for modified settings", async () => {
    const onReset = vi.fn();
    const groups = searchRegistry("", { default_plan_mode: "true" }, t, { modifiedOnly: true });
    const { container } = await renderUi(
      <SettingsSearchResults groups={groups} onOpen={() => undefined} onReset={onReset} modifiedOnly />,
    );
    const resets = container.querySelectorAll<HTMLButtonElement>("button[aria-label^='Reset']");
    expect(resets).toHaveLength(1);
    await actUi(() => resets[0].click());
    expect(onReset).toHaveBeenCalledWith("default-plan-mode");
  });

  it("says so when nothing matches", async () => {
    const { container } = await renderUi(
      <SettingsSearchResults groups={[]} onOpen={() => undefined} onReset={() => undefined} modifiedOnly={false} />,
    );
    expect(container.textContent).toContain("No settings match");
  });
});
