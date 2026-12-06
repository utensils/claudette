// @vitest-environment happy-dom

import { act } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanupUi, renderUi } from "../ui/test-render";
import { FilterSwitchRow } from "./FilterSwitchRow";

afterEach(async () => {
  await cleanupUi();
});

describe("FilterSwitchRow", () => {
  it("puts the label first and a switch named by it on the right", async () => {
    const { container } = await renderUi(
      <FilterSwitchRow label="Show archived" checked={false} onChange={() => {}} />,
    );
    const row = container.firstElementChild!;
    expect(container.querySelector('input[type="checkbox"]')).toBeNull();
    const [label, toggle] = [...row.children];
    expect(label.tagName).toBe("LABEL");
    expect(toggle.getAttribute("role")).toBe("switch");
    expect(toggle.getAttribute("aria-checked")).toBe("false");
    expect(label.getAttribute("for")).toBe(toggle.id);
  });

  it("toggles from the switch and from its label", async () => {
    const onChange = vi.fn();
    const { container } = await renderUi(
      <FilterSwitchRow label="View turn count" checked onChange={onChange} />,
    );
    const toggle = container.querySelector<HTMLButtonElement>("[role='switch']")!;
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    await act(async () => {
      toggle.click();
    });
    expect(onChange).toHaveBeenLastCalledWith(false);
    await act(async () => {
      container.querySelector("label")!.click();
    });
    expect(onChange).toHaveBeenCalledTimes(2);
  });
});
