// @vitest-environment happy-dom

import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FilterChip } from "./FilterChip";
import { FilterChipGroup } from "./FilterChipGroup";
import { ToggleChip } from "./ToggleChip";
import styles from "./Chip.module.css";
import { actUi, cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

describe("ToggleChip", () => {
  it("reflects pressed state in aria-pressed and the on class", async () => {
    const { container, rerender } = await renderUi(<ToggleChip pressed={false}>Plan</ToggleChip>);
    const b = container.querySelector("button")!;
    expect(b.getAttribute("aria-pressed")).toBe("false");
    expect(b.classList.contains(styles.pill)).toBe(true);
    expect(b.classList.contains(styles.on)).toBe(false);
    await rerender(<ToggleChip pressed>Plan</ToggleChip>);
    expect(b.getAttribute("aria-pressed")).toBe("true");
    expect(b.classList.contains(styles.on)).toBe(true);
  });

  it("calls onPressedChange with the next state and renders the mono value", async () => {
    const onPressedChange = vi.fn();
    const { container } = await renderUi(
      <ToggleChip pressed onPressedChange={onPressedChange} value="200k">
        Thinking
      </ToggleChip>,
    );
    const b = container.querySelector("button")!;
    expect(b.querySelector(`.${styles.value}`)!.textContent).toBe("200k");
    await actUi(() => b.click());
    expect(onPressedChange).toHaveBeenCalledWith(false);
  });

  it("lets an onClick handler cancel the toggle", async () => {
    const onPressedChange = vi.fn();
    const { container } = await renderUi(
      <ToggleChip pressed={false} onPressedChange={onPressedChange} onClick={(e) => e.preventDefault()}>
        Plan
      </ToggleChip>,
    );
    await actUi(() => container.querySelector("button")!.click());
    expect(onPressedChange).not.toHaveBeenCalled();
  });
});

describe("FilterChip", () => {
  it("is a toggle (aria-pressed) outside a group, with a mono count", async () => {
    const onSelect = vi.fn();
    const { container } = await renderUi(
      <FilterChip selected count={12} onSelect={onSelect}>All</FilterChip>,
    );
    const b = container.querySelector("button")!;
    expect(b.getAttribute("role")).toBeNull();
    expect(b.getAttribute("aria-pressed")).toBe("true");
    expect(b.classList.contains(styles.on)).toBe(true);
    expect(b.classList.contains(styles.tag)).toBe(true);
    expect(b.querySelector(`.${styles.value}`)!.textContent).toBe("12");
    await actUi(() => b.click());
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("honours an explicit mode", async () => {
    const { container } = await renderUi(<FilterChip mode="radio" selected={false}>Mine</FilterChip>);
    const b = container.querySelector("button")!;
    expect(b.getAttribute("role")).toBe("radio");
    expect(b.getAttribute("aria-checked")).toBe("false");
    expect(b.querySelector(`.${styles.value}`)).toBeNull();
  });
});

describe("FilterChipGroup", () => {
  type F = "all" | "running" | "done";
  function Harness({ initial, disabled }: { initial: F | null; disabled?: F }) {
    const [v, setV] = useState<F | null>(initial);
    return (
      <FilterChipGroup aria-label="Filter">
        {(["all", "running", "done"] as const).map((f) => (
          <FilterChip key={f} selected={v === f} disabled={disabled === f} onSelect={() => setV(f)} count={1}>
            {f}
          </FilterChip>
        ))}
      </FilterChipGroup>
    );
  }
  const chips = (c: HTMLElement) => Array.from(c.querySelectorAll<HTMLButtonElement>("button"));
  const key = (el: Element, k: string) =>
    el.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));

  it("renders a radiogroup of radios with one tab stop on the checked chip", async () => {
    const { container } = await renderUi(<Harness initial="running" />);
    const group = container.querySelector('[role="radiogroup"]')!;
    expect(group.getAttribute("aria-label")).toBe("Filter");
    expect(chips(container).map((b) => b.getAttribute("role"))).toEqual(["radio", "radio", "radio"]);
    expect(chips(container).map((b) => b.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    expect(chips(container).map((b) => b.tabIndex)).toEqual([-1, 0, -1]);
  });

  it("puts the tab stop on the first enabled chip when none is checked", async () => {
    const { container } = await renderUi(<Harness initial={null} disabled="all" />);
    expect(chips(container).map((b) => b.tabIndex)).toEqual([-1, 0, -1]);
  });

  it("moves focus and selection with arrow keys, skipping disabled chips", async () => {
    const { container } = await renderUi(<Harness initial="all" disabled="running" />);
    chips(container)[0].focus();
    await actUi(() => key(chips(container)[0], "ArrowRight"));
    expect(document.activeElement).toBe(chips(container)[2]);
    expect(chips(container)[2].getAttribute("aria-checked")).toBe("true");
    expect(chips(container).map((b) => b.tabIndex)).toEqual([-1, -1, 0]);
    await actUi(() => key(chips(container)[2], "Home"));
    expect(chips(container)[0].getAttribute("aria-checked")).toBe("true");
  });
});
