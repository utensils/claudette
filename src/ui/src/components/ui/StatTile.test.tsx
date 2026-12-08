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

  /** Like a browser: Enter activates on keydown, Space on keyup, unless
   *  the handler cancelled it. Returns the events for cancellation checks. */
  function pressLikeBrowser(el: HTMLElement, k: "Enter" | " ") {
    const down = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true });
    el.dispatchEvent(down);
    if (k === "Enter" && !down.defaultPrevented) el.click();
    const up = new KeyboardEvent("keyup", { key: k, bubbles: true, cancelable: true });
    el.dispatchEvent(up);
    if (k === " " && !up.defaultPrevented) el.click();
    return { down, up };
  }

  it("opens once on click", async () => {
    const onOpen = vi.fn();
    const { container } = await renderUi(<StatTile caption="Cost" metric="$1" onOpen={onOpen} />);
    await actUi(() => container.querySelector("button")!.click());
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  it.each([
    ["Enter", "Enter"],
    ["Space", " "],
  ] as const)("opens exactly once on a full %s press and cancels the native activation", async (_n, k) => {
    const onOpen = vi.fn();
    const { container } = await renderUi(<StatTile caption="Cost" metric="$1" onOpen={onOpen} />);
    const tile = container.querySelector("button")!;
    let events: ReturnType<typeof pressLikeBrowser> | undefined;
    await actUi(() => {
      events = pressLikeBrowser(tile, k);
    });
    expect(onOpen).toHaveBeenCalledTimes(1);
    // Enter's activation is on keydown; Space's is on keyup, and its
    // keydown is cancelled too so the page doesn't scroll.
    expect(events!.down.defaultPrevented).toBe(true);
    if (k === " ") expect(events!.up.defaultPrevented).toBe(true);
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
