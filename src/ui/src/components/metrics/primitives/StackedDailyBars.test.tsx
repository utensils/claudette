// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../../ui/test-render";
import { StackedDailyBars } from "./StackedDailyBars";
import { chartMax, dayTotal, seriesTotals, stackSegments, type StackDay } from "./stackedDaily";

afterEach(cleanupUi);

const series = [
  { key: "opus", label: "Opus" },
  { key: "haiku", label: "Haiku" },
];
const days: StackDay[] = [
  { date: "2026-12-01", values: { opus: 2, haiku: 1 } },
  { date: "2026-12-02", values: { opus: 4 } },
  { date: "2026-12-03", values: { haiku: 3, unknown: 99 } },
];

describe("stackedDaily helpers", () => {
  it("totals each series across days, ignoring series not in the legend", () => {
    expect(seriesTotals(series, days)).toEqual([6, 4]);
    expect(dayTotal(days[2], series)).toBe(3);
  });

  it("tops the axis at the tallest day or the average, never zero", () => {
    expect(chartMax(series, days)).toBe(4);
    expect(chartMax(series, days, 10)).toBe(10);
    expect(chartMax(series, [])).toBe(1);
  });

  it("stacks segments bottom-up and drops zero values", () => {
    expect(stackSegments(days[0], series, 4, 100)).toEqual([
      { index: 0, y: 50, h: 50 },
      { index: 1, y: 25, h: 25 },
    ]);
    expect(stackSegments(days[1], series, 4, 100)).toHaveLength(1);
  });
});

describe("StackedDailyBars", () => {
  it("draws the marker, the average line and a legend with per-series totals", async () => {
    const { container } = await renderUi(
      <StackedDailyBars
        series={series}
        days={days}
        title="Cost per day"
        marker={{ date: "2026-12-02", label: "model recorded from here" }}
        average={{ value: 3, label: "3 / day average" }}
        formatValue={(n) => `$${n}`}
      />,
    );
    expect(container.querySelector("[data-testid=chart-marker]")).not.toBeNull();
    expect(container.querySelector("[data-testid=chart-average]")).not.toBeNull();
    expect(container.textContent).toContain("model recorded from here");
    expect(container.textContent).toContain("3 / day average");
    const legend = [...container.querySelectorAll("li")].map((li) => li.textContent);
    expect(legend).toEqual(["Opus$6", "Haiku$4"]);
    // No click handler: days are not buttons.
    expect(container.querySelector("[role=button]")).toBeNull();
  });

  it("draws a zero average on the baseline of an all-zero range", async () => {
    const zeros: StackDay[] = [
      { date: "2026-12-01", values: {} },
      { date: "2026-12-02", values: { opus: 0 } },
    ];
    const { container } = await renderUi(
      <StackedDailyBars series={series} days={zeros} title="t" average={{ value: 0, label: "$0 / day average" }} />,
    );
    const line = container.querySelector("[data-testid=chart-average]");
    expect(line).not.toBeNull();
    expect(line!.getAttribute("y1")).toBe("100");
    expect(container.textContent).toContain("$0 / day average");
  });

  it("draws no average line for a non-finite or negative average", async () => {
    for (const value of [Number.NaN, -1]) {
      const { container } = await renderUi(
        <StackedDailyBars series={series} days={days} title="t" average={{ value, label: "avg" }} />,
      );
      expect(container.querySelector("[data-testid=chart-average]")).toBeNull();
      await cleanupUi();
    }
  });

  it("marks a recorded day that totals zero on the baseline, but not an empty day", async () => {
    const zeros: StackDay[] = [
      { date: "2026-12-01", values: {}, recorded: true },
      { date: "2026-12-02", values: {} },
      { date: "2026-12-03", values: { opus: 0 }, recorded: true },
      { date: "2026-12-04", values: { opus: 2 }, recorded: true },
    ];
    const { container } = await renderUi(
      <StackedDailyBars series={series} days={zeros} title="t" onDayClick={() => undefined} />,
    );
    const marked = [...container.querySelectorAll("[data-testid=chart-zero]")].map(
      (el) => el.closest("g")?.getAttribute("data-date"),
    );
    expect(marked).toEqual(["2026-12-01", "2026-12-03"]);
    // The mark is drawn, not counted: the day still reads as zero.
    expect(container.querySelector('[data-day="2026-12-01"]')?.getAttribute("aria-label")).toBe("2026-12-01: 0");
  });

  it("omits the marker when its date isn't in the range", async () => {
    const { container } = await renderUi(
      <StackedDailyBars series={series} days={days} title="t" marker={{ date: "2025-01-01", label: "x" }} />,
    );
    expect(container.querySelector("[data-testid=chart-marker]")).toBeNull();
  });

  it("reports a clicked day by click and by keyboard", async () => {
    const onDayClick = vi.fn();
    const { container } = await renderUi(
      <StackedDailyBars series={series} days={days} title="t" onDayClick={onDayClick} />,
    );
    const day = container.querySelector<SVGRectElement>('[data-day="2026-12-02"]')!;
    expect(day.getAttribute("role")).toBe("button");
    await actUi(() => day.dispatchEvent(new MouseEvent("click", { bubbles: true })));
    expect(onDayClick).toHaveBeenLastCalledWith("2026-12-02");
    const other = container.querySelector('[data-day="2026-12-03"]')!;
    await actUi(() =>
      other.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true })),
    );
    expect(onDayClick).toHaveBeenLastCalledWith("2026-12-03");
  });
});

describe("StackedDailyBars.module.css", () => {
  const css = readFileSync(join(__dirname, "StackedDailyBars.module.css"), "utf8");

  it("colours series with neutral data tokens, never the accent", () => {
    const swatches = css.match(/\.series\d[^{]*{[^}]*}/g) ?? [];
    expect(swatches.length).toBe(5);
    for (const rule of swatches) {
      expect(rule).not.toMatch(/--data-highlight|--accent-primary|--accent-text/);
      expect(rule).toMatch(/var\(--(data-base|data-track|text-faint|text-primary)\)/);
    }
  });

  it("dashes the marker and average lines", () => {
    expect(css).toMatch(/\.markerLine,\s*\.averageLine\s*{[^}]*stroke-dasharray/);
  });
});
