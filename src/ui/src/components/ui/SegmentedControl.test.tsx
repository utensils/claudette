// @vitest-environment happy-dom

import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SegmentedControl, type SegmentedOption } from "./SegmentedControl";
import { nextRovingIndex } from "./roving";
import styles from "./SegmentedControl.module.css";
import { actUi, cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

type Range = "today" | "7d" | "30d";
const OPTIONS: SegmentedOption<Range>[] = [
  { value: "today", label: "Today" },
  { value: "7d", label: "7 days" },
  { value: "30d", label: "30 days" },
];

function key(target: Element, k: string) {
  target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
}

describe("nextRovingIndex", () => {
  const none = [false, false, false];
  it("wraps forward and backward", () => {
    expect(nextRovingIndex("ArrowRight", 2, none)).toBe(0);
    expect(nextRovingIndex("ArrowLeft", 0, none)).toBe(2);
    expect(nextRovingIndex("ArrowDown", 0, none)).toBe(1);
    expect(nextRovingIndex("ArrowUp", 1, none)).toBe(0);
  });
  it("skips disabled entries and handles Home/End", () => {
    expect(nextRovingIndex("ArrowRight", 0, [false, true, false])).toBe(2);
    expect(nextRovingIndex("Home", 2, [true, false, false])).toBe(1);
    expect(nextRovingIndex("End", 0, [false, false, true])).toBe(1);
  });
  it("respects orientation and ignores other keys", () => {
    expect(nextRovingIndex("ArrowRight", 0, none, "vertical")).toBeNull();
    expect(nextRovingIndex("ArrowDown", 0, none, "horizontal")).toBeNull();
    expect(nextRovingIndex("Enter", 0, none)).toBeNull();
    expect(nextRovingIndex("ArrowRight", 0, [true, true])).toBeNull();
  });
  it("starts from the ends when nothing is current", () => {
    expect(nextRovingIndex("ArrowDown", -1, none)).toBe(0);
    expect(nextRovingIndex("ArrowUp", -1, none)).toBe(2);
  });
});

describe("SegmentedControl", () => {
  it("renders a radiogroup with one checked radio in the tab order", async () => {
    const { container } = await renderUi(
      <SegmentedControl options={OPTIONS} value="7d" onChange={() => {}} aria-label="Range" />,
    );
    const group = container.querySelector('[role="radiogroup"]')!;
    expect(group.getAttribute("aria-label")).toBe("Range");
    const radios = Array.from(container.querySelectorAll('[role="radio"]'));
    expect(radios.map((r) => r.getAttribute("aria-checked"))).toEqual(["false", "true", "false"]);
    expect(radios.map((r) => r.getAttribute("tabindex"))).toEqual(["-1", "0", "-1"]);
    expect(radios[1].classList.contains(styles.selected)).toBe(true);
  });

  it("calls onChange on click, not when clicking the selected option", async () => {
    const onChange = vi.fn();
    const { container } = await renderUi(
      <SegmentedControl options={OPTIONS} value="today" onChange={onChange} aria-label="Range" />,
    );
    const radios = Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]'));
    await actUi(() => radios[0].click());
    expect(onChange).not.toHaveBeenCalled();
    await actUi(() => radios[2].click());
    expect(onChange).toHaveBeenCalledWith("30d");
  });

  it("moves selection and focus with the arrow keys", async () => {
    function Harness() {
      const [v, setV] = useState<Range>("today");
      return <SegmentedControl options={OPTIONS} value={v} onChange={setV} aria-label="Range" />;
    }
    const { container } = await renderUi(<Harness />);
    const radios = () => Array.from(container.querySelectorAll<HTMLButtonElement>('[role="radio"]'));
    radios()[0].focus();
    await actUi(() => key(radios()[0], "ArrowRight"));
    expect(radios()[1].getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement).toBe(radios()[1]);
    await actUi(() => key(radios()[1], "ArrowLeft"));
    await actUi(() => key(radios()[0], "ArrowLeft"));
    expect(radios()[2].getAttribute("aria-checked")).toBe("true");
  });

  it("keeps the first enabled option tabbable when value matches nothing", async () => {
    const { container } = await renderUi(
      <SegmentedControl
        options={[{ value: "today", label: "Today", disabled: true }, ...OPTIONS.slice(1)]}
        value={"none" as Range}
        onChange={() => {}}
      />,
    );
    const radios = Array.from(container.querySelectorAll('[role="radio"]'));
    expect(radios.map((r) => r.getAttribute("tabindex"))).toEqual(["-1", "0", "-1"]);
  });

  it("keeps the group tabbable when the selected option is disabled", async () => {
    const { container } = await renderUi(
      <SegmentedControl
        options={[{ value: "today", label: "Today", disabled: true }, ...OPTIONS.slice(1)]}
        value="today"
        onChange={() => {}}
        aria-label="Range"
      />,
    );
    const radios = Array.from(container.querySelectorAll('[role="radio"]'));
    expect(radios[0].getAttribute("aria-checked")).toBe("true");
    expect(radios.map((r) => r.getAttribute("tabindex"))).toEqual(["-1", "0", "-1"]);
  });
});
