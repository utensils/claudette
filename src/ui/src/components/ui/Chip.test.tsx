// @vitest-environment happy-dom

import { afterEach, describe, expect, it, vi } from "vitest";
import { FilterChip } from "./FilterChip";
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
  it("is a radio by default, with aria-checked and a mono count", async () => {
    const onSelect = vi.fn();
    const { container } = await renderUi(
      <div role="radiogroup" aria-label="Filter">
        <FilterChip selected count={12} onSelect={onSelect}>All</FilterChip>
        <FilterChip selected={false} count={0} onSelect={onSelect}>Running</FilterChip>
      </div>,
    );
    const [all, running] = Array.from(container.querySelectorAll("button"));
    expect(all.getAttribute("role")).toBe("radio");
    expect(all.getAttribute("aria-checked")).toBe("true");
    expect(running.getAttribute("aria-checked")).toBe("false");
    expect(all.classList.contains(styles.on)).toBe(true);
    expect(all.classList.contains(styles.tag)).toBe(true);
    expect(running.querySelector(`.${styles.value}`)!.textContent).toBe("0");
    await actUi(() => running.click());
    expect(onSelect).toHaveBeenCalledTimes(1);
  });

  it("uses aria-pressed in toggle mode", async () => {
    const { container } = await renderUi(<FilterChip mode="toggle" selected>Mine</FilterChip>);
    const b = container.querySelector("button")!;
    expect(b.getAttribute("role")).toBeNull();
    expect(b.getAttribute("aria-pressed")).toBe("true");
    expect(b.querySelector(`.${styles.value}`)).toBeNull();
  });
});
