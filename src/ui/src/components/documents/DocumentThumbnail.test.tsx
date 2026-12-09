// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import "../../i18n";

vi.mock("../../services/tauri", () => ({ openUrl: vi.fn() }));

const frameProps = vi.hoisted(() => ({ calls: [] as Record<string, unknown>[] }));
vi.mock("./DocumentFrame", () => ({
  DocumentFrame: (props: Record<string, unknown>) => {
    frameProps.calls.push(props);
    return <iframe data-testid="frame" title="" />;
  },
}));

const { DocumentThumbnail } = await import("./DocumentThumbnail");
const { MAX_LIVE_THUMBNAILS, thumbnailSlotStats } = await import("./thumbnailSlots");

type Callback = (entries: Partial<IntersectionObserverEntry>[]) => void;
interface Watch {
  callback: Callback;
  target: Element | null;
  rootMargin: string;
  root: Element | Document | null;
}
const observers: Watch[] = [];

class FakeIntersectionObserver {
  private watch: Watch;
  constructor(callback: Callback, options?: IntersectionObserverInit) {
    this.watch = { callback, target: null, rootMargin: options?.rootMargin ?? "0px", root: options?.root ?? null };
    observers.push(this.watch);
  }
  observe(target: Element) {
    this.watch.target = target;
  }
  disconnect() {
    this.watch.target = null;
  }
  unobserve() {}
  takeRecords() {
    return [];
  }
}

/** Where `target` is: on screen, only inside the 200px preload margin, or away. */
async function place(target: Element, where: "visible" | "margin" | "away") {
  await actUi(() => {
    for (const w of observers) {
      if (w.target !== target) continue;
      const inside = w.rootMargin === "0px" ? where === "visible" : where !== "away";
      w.callback([{ isIntersecting: inside }]);
    }
  });
}

const boxesIn = (container: HTMLElement) => [
  ...container.querySelectorAll('[data-testid="document-thumbnail"]'),
];
const mounted = (box: Element) => box.querySelector("iframe") !== null;

const ID = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

describe("DocumentThumbnail", () => {
  beforeEach(() => {
    observers.length = 0;
    frameProps.calls.length = 0;
    vi.stubGlobal("IntersectionObserver", FakeIntersectionObserver);
  });
  afterEach(async () => {
    await cleanupUi();
    vi.unstubAllGlobals();
  });

  it("observes against its scrolling ancestor, so the preload margin reaches past its clip", async () => {
    const { container } = await renderUi(
      <div data-testid="scroller" style={{ overflowY: "auto" }}>
        <div>
          <DocumentThumbnail documentId={ID} version={1} />
        </div>
      </div>,
    );
    const scroller = container.querySelector('[data-testid="scroller"]');
    expect(observers).toHaveLength(2);
    expect(observers.every((o) => o.root === scroller)).toBe(true);
  });

  it("mounts no frame while it is off screen", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={1} />);
    expect(container.querySelector("iframe")).toBeNull();
    expect(thumbnailSlotStats()).toEqual({ live: 0, waiting: 0 });
  });

  it("mounts the frame when it nears the viewport and unmounts it on leaving", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={3} />);
    const box = container.querySelector('[data-testid="document-thumbnail"]')!;

    await place(box, "visible");
    expect(container.querySelector("iframe")).not.toBeNull();
    expect(thumbnailSlotStats().live).toBe(1);

    await place(box, "away");
    expect(container.querySelector("iframe")).toBeNull();
    expect(thumbnailSlotStats().live).toBe(0);
  });

  it("is non-interactive and passes no selection or link handlers", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={3} />);
    await place(container.querySelector('[data-testid="document-thumbnail"]')!, "visible");

    const wrapper = container.querySelector("iframe")!.parentElement!.parentElement!;
    expect(wrapper.getAttribute("aria-hidden")).toBe("true");
    expect(wrapper.hasAttribute("inert")).toBe(true);
    const props = frameProps.calls.at(-1)!;
    expect(props.interactive).toBe(false);
    expect(props.onSelection).toBeUndefined();
    expect(props.onOpenLink).toBeUndefined();
    expect(props.documentId).toBe(ID);
    expect(props.version).toBe(3);
  });

  it("holds the cap with 200 thumbnails in view and hands slots on as others leave", async () => {
    const { container } = await renderUi(
      <div>
        {Array.from({ length: 200 }, (_, i) => (
          <DocumentThumbnail key={i} documentId={`doc-${i}`} version={1} />
        ))}
      </div>,
    );
    const boxes = boxesIn(container);
    expect(boxes).toHaveLength(200);
    for (const box of boxes) await place(box, "visible");

    expect(container.querySelectorAll("iframe")).toHaveLength(MAX_LIVE_THUMBNAILS);
    expect(thumbnailSlotStats()).toEqual({
      live: MAX_LIVE_THUMBNAILS,
      waiting: 200 - MAX_LIVE_THUMBNAILS,
    });

    // The first one scrolls away: the next in line gets its slot.
    await place(boxes[0], "away");
    expect(container.querySelectorAll("iframe")).toHaveLength(MAX_LIVE_THUMBNAILS);
    expect(mounted(boxes[MAX_LIVE_THUMBNAILS])).toBe(true);
    expect(mounted(boxes[0])).toBe(false);

    // A queued one that leaves never mounts and never holds a slot.
    await place(boxes[100], "away");
    expect(thumbnailSlotStats().waiting).toBe(200 - MAX_LIVE_THUMBNAILS - 2);
  });

  it("gives every card on screen a frame when margin cards hold the slots", async () => {
    const total = MAX_LIVE_THUMBNAILS + 12;
    const { container } = await renderUi(
      <div>
        {Array.from({ length: total }, (_, i) => (
          <DocumentThumbnail key={i} documentId={`doc-${i}`} version={1} />
        ))}
      </div>,
    );
    const boxes = boxesIn(container);
    // The user scrolled down: the first cards are only inside the margin and
    // took every slot while they were on screen.
    for (const box of boxes.slice(0, MAX_LIVE_THUMBNAILS)) await place(box, "margin");
    expect(thumbnailSlotStats().live).toBe(MAX_LIVE_THUMBNAILS);

    // Twelve more scroll into view. Every one of them gets a frame.
    const visible = boxes.slice(MAX_LIVE_THUMBNAILS);
    for (const box of visible) await place(box, "visible");
    expect(visible.every(mounted)).toBe(true);
    expect(container.querySelectorAll("iframe")).toHaveLength(MAX_LIVE_THUMBNAILS);
  });

  it("a margin card yields its slot to a visible one, and gets a slot back when one frees", async () => {
    const { container } = await renderUi(
      <div>
        {Array.from({ length: MAX_LIVE_THUMBNAILS + 1 }, (_, i) => (
          <DocumentThumbnail key={i} documentId={`doc-${i}`} version={1} />
        ))}
      </div>,
    );
    const boxes = boxesIn(container);
    for (const box of boxes.slice(0, MAX_LIVE_THUMBNAILS)) await place(box, "margin");
    const waiter = boxes[MAX_LIVE_THUMBNAILS];

    await place(waiter, "visible");
    expect(mounted(waiter)).toBe(true);
    // The newest margin holder gave way; it still wants a frame.
    const yielded = boxes.slice(0, MAX_LIVE_THUMBNAILS).filter((b) => !mounted(b));
    expect(yielded).toHaveLength(1);
    expect(thumbnailSlotStats()).toEqual({ live: MAX_LIVE_THUMBNAILS, waiting: 1 });

    await place(boxes[0], "away");
    expect(mounted(yielded[0])).toBe(true);
    expect(thumbnailSlotStats()).toEqual({ live: MAX_LIVE_THUMBNAILS, waiting: 0 });
  });

  it("a visible card never loses its slot to a margin one", async () => {
    const { container } = await renderUi(
      <div>
        {Array.from({ length: MAX_LIVE_THUMBNAILS + 1 }, (_, i) => (
          <DocumentThumbnail key={i} documentId={`doc-${i}`} version={1} />
        ))}
      </div>,
    );
    const boxes = boxesIn(container);
    for (const box of boxes.slice(0, MAX_LIVE_THUMBNAILS)) await place(box, "visible");
    await place(boxes[MAX_LIVE_THUMBNAILS], "margin");
    expect(mounted(boxes[MAX_LIVE_THUMBNAILS])).toBe(false);
    expect(boxes.slice(0, MAX_LIVE_THUMBNAILS).every(mounted)).toBe(true);
  });

  it("leaks no slots or observers after rapid scrolling and unmounting", async () => {
    const { container } = await renderUi(
      <div>
        {Array.from({ length: 60 }, (_, i) => (
          <DocumentThumbnail key={i} documentId={`doc-${i}`} version={1} />
        ))}
      </div>,
    );
    const boxes = boxesIn(container);
    const states = ["visible", "margin", "away"] as const;
    for (let round = 0; round < 5; round++) {
      for (const [i, box] of boxes.entries()) await place(box, states[(i + round) % 3]);
    }
    expect(container.querySelectorAll("iframe").length).toBeLessThanOrEqual(MAX_LIVE_THUMBNAILS);

    await cleanupUi();
    expect(thumbnailSlotStats()).toEqual({ live: 0, waiting: 0 });
    expect(observers.every((o) => o.target === null)).toBe(true);
  });

  it("returns its slot when it unmounts", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={1} />);
    await place(container.querySelector('[data-testid="document-thumbnail"]')!, "visible");
    expect(thumbnailSlotStats().live).toBe(1);
    await cleanupUi();
    expect(thumbnailSlotStats()).toEqual({ live: 0, waiting: 0 });
  });
});
