import { describe, expect, it } from "vitest";
import { scrollEdges, scrollLeftToReveal, wheelScrollDelta } from "./endpointTabScroll";

describe("scrollEdges", () => {
  it("reports nothing to scroll when everything fits", () => {
    expect(scrollEdges({ scrollLeft: 0, scrollWidth: 400, clientWidth: 400 })).toEqual({
      left: false,
      right: false,
    });
  });

  it("reports hidden tabs on the right at the start, both in the middle, left at the end", () => {
    const strip = { scrollWidth: 1000, clientWidth: 400 };
    expect(scrollEdges({ ...strip, scrollLeft: 0 })).toEqual({ left: false, right: true });
    expect(scrollEdges({ ...strip, scrollLeft: 300 })).toEqual({ left: true, right: true });
    expect(scrollEdges({ ...strip, scrollLeft: 600 })).toEqual({ left: true, right: false });
  });

  it("ignores a sub-pixel remainder at either end", () => {
    const strip = { scrollWidth: 1000, clientWidth: 400 };
    expect(scrollEdges({ ...strip, scrollLeft: 0.6 }).left).toBe(false);
    expect(scrollEdges({ ...strip, scrollLeft: 599.4 }).right).toBe(false);
  });
});

describe("scrollLeftToReveal", () => {
  const view = { scrollLeft: 300, clientWidth: 400 };

  it("does not move for a tab that is already in view", () => {
    expect(scrollLeftToReveal(view, { offsetLeft: 420, offsetWidth: 120 })).toBe(300);
  });

  it("scrolls back just far enough for a tab hidden on the left", () => {
    expect(scrollLeftToReveal(view, { offsetLeft: 200, offsetWidth: 120 })).toBe(136);
    // Never past the start.
    expect(scrollLeftToReveal(view, { offsetLeft: 10, offsetWidth: 120 })).toBe(0);
  });

  it("scrolls forward just far enough for a tab hidden on the right", () => {
    expect(scrollLeftToReveal(view, { offsetLeft: 760, offsetWidth: 120 })).toBe(544);
  });

  it("keeps the tab clear of the faded edge by the margin", () => {
    // Fully inside the box, but under the right-hand fade.
    expect(scrollLeftToReveal(view, { offsetLeft: 550, offsetWidth: 120 })).toBe(334);
    expect(scrollLeftToReveal(view, { offsetLeft: 550, offsetWidth: 120 }, 0)).toBe(300);
  });
});

describe("wheelScrollDelta", () => {
  const middle = { left: true, right: true };

  it("turns a vertical wheel into sideways movement", () => {
    expect(wheelScrollDelta({ deltaX: 0, deltaY: 120 }, middle)).toBe(120);
    expect(wheelScrollDelta({ deltaX: 0, deltaY: -120 }, middle)).toBe(-120);
  });

  it("leaves a gesture that is already horizontal to the browser", () => {
    expect(wheelScrollDelta({ deltaX: 80, deltaY: 10 }, middle)).toBe(0);
  });

  it("lets the page scroll once the strip has reached that end", () => {
    expect(wheelScrollDelta({ deltaX: 0, deltaY: 120 }, { left: true, right: false })).toBe(0);
    expect(wheelScrollDelta({ deltaX: 0, deltaY: -120 }, { left: false, right: true })).toBe(0);
    // And when nothing overflows at all.
    expect(wheelScrollDelta({ deltaX: 0, deltaY: 120 }, { left: false, right: false })).toBe(0);
  });
});
