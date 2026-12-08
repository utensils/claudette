// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { join } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { StatTile } from "./StatTile";
import styles from "./StatTile.module.css";
import { actUi, cleanupUi, renderUi } from "./test-render";

afterEach(cleanupUi);

const css = readFileSync(join(__dirname, "StatTile.module.css"), "utf8");

function rule(selector: string): string {
  const re = new RegExp(`(?:^|\\n)${selector.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\s*{([^}]*)}`);
  const match = css.match(re);
  if (!match) throw new Error(`selector ${selector} not found`);
  return match[1];
}

const LONG = "Sessions that finished cleanly across every repository · 30 days";

function key(el: Element, type: "keydown" | "keyup", k: string) {
  el.dispatchEvent(new KeyboardEvent(type, { key: k, bubbles: true, cancelable: true }));
}

describe("StatTile with onOpen", () => {
  it("renders the whole tile as one button with the arrow last in the caption row", async () => {
    const { container } = await renderUi(
      <div style={{ width: "170px" }}>
        <StatTile caption={LONG} metric="29" onOpen={() => {}} tileId="sessions" />
      </div>,
    );
    const tile = container.querySelector("button")!;
    expect(tile.getAttribute("type")).toBe("button");
    expect(tile.getAttribute("data-metric-tile")).toBe("sessions");
    expect(container.querySelectorAll("button")).toHaveLength(1);
    const row = tile.querySelector(`.${styles.captionRow}`)!;
    expect(row.children).toHaveLength(2);
    expect(row.children[0].classList.contains(styles.captionText)).toBe(true);
    expect(row.children[0].textContent).toBe(LONG);
    expect(row.children[1].getAttribute("data-icon")).toBe("arrow-up-right");
    expect(row.children[1].classList.contains(styles.openIcon)).toBe(true);
  });

  it("opens on click, Enter (keydown) and Space (keyup), once each", async () => {
    const onOpen = vi.fn();
    const { container } = await renderUi(<StatTile caption="Cost" metric="$1" onOpen={onOpen} />);
    const tile = container.querySelector("button")!;
    await actUi(() => tile.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
    await actUi(() => key(tile, "keydown", "Enter"));
    expect(onOpen).toHaveBeenCalledTimes(2);
    await actUi(() => key(tile, "keydown", " "));
    expect(onOpen).toHaveBeenCalledTimes(2);
    await actUi(() => key(tile, "keyup", " "));
    expect(onOpen).toHaveBeenCalledTimes(3);
  });

  it("keeps the static section when there is no onOpen", async () => {
    const { container } = await renderUi(<StatTile caption="Cost" metric="$1" />);
    expect(container.firstElementChild!.tagName).toBe("SECTION");
    expect(container.querySelector("button")).toBeNull();
    expect(container.querySelector("[data-icon]")).toBeNull();
  });
});

// happy-dom has no layout engine, so a box-overlap check is impossible;
// these are the flex and truncation rules that keep the caption's box
// clear of the icon's at any width, the 170px auto-fit floor included.
describe("StatTile caption row CSS", () => {
  it("lays the caption and the arrow out as flex siblings", () => {
    const body = rule(".captionRow");
    expect(body).toMatch(/display:\s*flex/);
    expect(body).toMatch(/min-width:\s*0/);
  });

  it("truncates the caption with an ellipsis instead of running under the arrow", () => {
    const body = rule(".captionText");
    expect(body).toMatch(/flex:\s*1 1 auto/);
    expect(body).toMatch(/min-width:\s*0/);
    expect(body).toMatch(/white-space:\s*nowrap/);
    expect(body).toMatch(/overflow:\s*hidden/);
    expect(body).toMatch(/text-overflow:\s*ellipsis/);
  });

  it("gives the arrow its own space and never lets it shrink", () => {
    expect(rule(".openIcon")).toMatch(/flex:\s*none/);
  });

  it("dims the arrow at rest and brightens it on hover and keyboard focus", () => {
    expect(rule(".openIcon")).toMatch(/color:\s*var\(--text-faint\)/);
    const active = css.match(
      /\.interactive:hover \.openIcon,\s*\.interactive:focus-visible \.openIcon\s*{([^}]*)}/,
    );
    expect(active?.[1]).toMatch(/color:\s*var\(--text-primary\)/);
  });

  it("shows the focus ring on the tile", () => {
    expect(rule(".interactive:focus-visible")).toMatch(/outline:\s*2px solid var\(--focus-ring\)/);
  });
});
