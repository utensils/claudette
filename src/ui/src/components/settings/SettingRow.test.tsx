// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("react-i18next", () => ({
  initReactI18next: { type: "3rdParty", init: () => undefined },
  useTranslation: () => ({
    t: (key: string, values?: Record<string, string>) =>
      values?.label ? `${key}:${values.label}` : key,
  }),
}));

import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import { SettingRow, SettingToggle } from "./SettingRow";
import { onSettingsChanged } from "./settingsChangeEvents";

afterEach(async () => {
  await cleanupUi();
});

describe("SettingRow", () => {
  it("shows no tag or reset while the value is the default", async () => {
    const { container } = await renderUi(
      <SettingRow label="Plan mode" description="Start in plan mode" onReset={() => undefined}>
        <SettingToggle checked={false} label="Plan mode" onChange={() => undefined} />
      </SettingRow>,
    );
    expect(container.textContent).toContain("Plan mode");
    expect(container.textContent).toContain("Start in plan mode");
    expect(container.textContent).not.toContain("row_modified");
    expect(container.querySelector("button[aria-label^='row_reset_aria']")).toBeNull();
  });

  it("shows the Modified tag and a Reset that calls the section setter", async () => {
    const onReset = vi.fn();
    const { container } = await renderUi(
      <SettingRow id="default-plan-mode" label="Plan mode" modified onReset={onReset} />,
    );
    expect(container.textContent).toContain("row_modified");
    expect(container.querySelector("[data-setting-id='default-plan-mode']")).not.toBeNull();
    const reset = container.querySelector<HTMLButtonElement>("button[aria-label^='row_reset_aria']");
    expect(reset?.getAttribute("aria-label")).toBe("row_reset_aria:Plan mode");
    await actUi(() => reset?.click());
    expect(onReset).toHaveBeenCalledTimes(1);
  });

  it("announces a change when the modified state flips, not on mount", async () => {
    const listener = vi.fn();
    const off = onSettingsChanged(listener);
    const { rerender } = await renderUi(<SettingRow label="A" modified={false} />);
    expect(listener).not.toHaveBeenCalled();
    await rerender(<SettingRow label="A" modified onReset={() => undefined} />);
    expect(listener).toHaveBeenCalledTimes(1);
    off();
  });
});

describe("SettingToggle", () => {
  it("is a switch that reports the next value", async () => {
    const onChange = vi.fn();
    const { container } = await renderUi(
      <SettingToggle checked={false} label="Chrome" onChange={onChange} />,
    );
    const toggle = container.querySelector<HTMLButtonElement>("[role='switch']");
    expect(toggle?.getAttribute("aria-checked")).toBe("false");
    expect(toggle?.getAttribute("aria-label")).toBe("Chrome");
    await actUi(() => toggle?.click());
    expect(onChange).toHaveBeenCalledWith(true);
  });
});
