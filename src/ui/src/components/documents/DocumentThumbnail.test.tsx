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
const observers: { callback: Callback; target: Element | null }[] = [];

class FakeIntersectionObserver {
  private record: { callback: Callback; target: Element | null };
  constructor(callback: Callback) {
    this.record = { callback, target: null };
    observers.push(this.record);
  }
  observe(target: Element) {
    this.record.target = target;
  }
  disconnect() {
    this.record.target = null;
  }
  unobserve() {}
  takeRecords() {
    return [];
  }
}

/** Report `target` as inside or outside the viewport. */
async function setIntersecting(target: Element, isIntersecting: boolean) {
  const record = observers.find((o) => o.target === target);
  if (!record) throw new Error("target is not observed");
  await actUi(() => record.callback([{ isIntersecting }]));
}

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

  it("mounts no frame while it is off screen", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={1} />);
    expect(container.querySelector("iframe")).toBeNull();
    expect(thumbnailSlotStats()).toEqual({ live: 0, waiting: 0 });
  });

  it("mounts the frame when it nears the viewport and unmounts it on leaving", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={3} />);
    const box = container.querySelector('[data-testid="document-thumbnail"]')!;

    await setIntersecting(box, true);
    expect(container.querySelector("iframe")).not.toBeNull();
    expect(thumbnailSlotStats().live).toBe(1);

    await setIntersecting(box, false);
    expect(container.querySelector("iframe")).toBeNull();
    expect(thumbnailSlotStats().live).toBe(0);
  });

  it("is non-interactive and passes no selection or link handlers", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={3} />);
    await setIntersecting(container.querySelector('[data-testid="document-thumbnail"]')!, true);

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
    const boxes = [...container.querySelectorAll('[data-testid="document-thumbnail"]')];
    expect(boxes).toHaveLength(200);
    for (const box of boxes) await setIntersecting(box, true);

    expect(container.querySelectorAll("iframe")).toHaveLength(MAX_LIVE_THUMBNAILS);
    expect(thumbnailSlotStats()).toEqual({ live: MAX_LIVE_THUMBNAILS, waiting: 192 });

    // The first one scrolls away: the next in line gets its slot.
    await setIntersecting(boxes[0], false);
    expect(container.querySelectorAll("iframe")).toHaveLength(MAX_LIVE_THUMBNAILS);
    expect(boxes[8].querySelector("iframe")).not.toBeNull();
    expect(boxes[0].querySelector("iframe")).toBeNull();

    // A queued one that leaves never mounts and never holds a slot.
    await setIntersecting(boxes[100], false);
    expect(thumbnailSlotStats().waiting).toBe(190);
  });

  it("returns its slot when it unmounts", async () => {
    const { container } = await renderUi(<DocumentThumbnail documentId={ID} version={1} />);
    await setIntersecting(container.querySelector('[data-testid="document-thumbnail"]')!, true);
    expect(thumbnailSlotStats().live).toBe(1);
    await cleanupUi();
    expect(thumbnailSlotStats()).toEqual({ live: 0, waiting: 0 });
  });
});
