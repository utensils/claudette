// @vitest-environment happy-dom

import { afterEach, describe, expect, it } from "vitest";
import { StatTile } from "./StatTile";
import { Surface } from "./Surface";
import surfaceStyles from "./Surface.module.css";
import tileStyles from "./StatTile.module.css";
import { cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

describe("Surface", () => {
  it("defaults to a level 2 raised div", async () => {
    const { container } = await renderUi(<Surface>card</Surface>);
    const el = container.firstElementChild!;
    expect(el.tagName).toBe("DIV");
    expect(el.getAttribute("data-level")).toBe("2");
    expect(el.classList.contains(surfaceStyles.raised)).toBe(true);
    expect(el.classList.contains(surfaceStyles.overlay)).toBe(false);
  });

  it("renders level 3 as an overlay with md or lg shadow and honours `as`", async () => {
    const { container } = await renderUi(
      <>
        <Surface level={3} as="section" aria-label="Menu">a</Surface>
        <Surface level={3} shadow="lg">b</Surface>
      </>,
    );
    const [menu, modal] = Array.from(container.children);
    expect(menu.tagName).toBe("SECTION");
    expect(menu.getAttribute("aria-label")).toBe("Menu");
    expect(menu.classList.contains(surfaceStyles.overlay)).toBe(true);
    expect(menu.classList.contains(surfaceStyles.shadowMd)).toBe(true);
    expect(modal.classList.contains(surfaceStyles.shadowLg)).toBe(true);
  });
});

describe("StatTile", () => {
  it("renders caption, metric, chart slot and context on a raised section", async () => {
    const { container } = await renderUi(
      <StatTile caption="Cost · 30 days" metric="$58.71" context="Up 12% on last month">
        <svg data-testid="chart" />
      </StatTile>,
    );
    const tile = container.firstElementChild!;
    expect(tile.tagName).toBe("SECTION");
    expect(tile.classList.contains(surfaceStyles.raised)).toBe(true);
    expect(tile.querySelector(`.${tileStyles.caption}`)!.textContent).toBe("Cost · 30 days");
    expect(tile.querySelector(`.${tileStyles.metric}`)!.textContent).toBe("$58.71");
    expect(tile.querySelector(`.${tileStyles.chart} [data-testid="chart"]`)).not.toBeNull();
    expect(tile.querySelector(`.${tileStyles.context}`)!.textContent).toBe("Up 12% on last month");
  });

  it("omits the chart and context rows when not provided", async () => {
    const { container } = await renderUi(<StatTile caption="Sessions" metric="42" as="div" />);
    const tile = container.firstElementChild!;
    expect(tile.tagName).toBe("DIV");
    expect(tile.querySelector(`.${tileStyles.chart}`)).toBeNull();
    expect(tile.querySelector(`.${tileStyles.context}`)).toBeNull();
  });
});
