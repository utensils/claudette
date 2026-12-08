// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";

const openUrl = vi.fn((_url: string) => Promise.resolve());
vi.mock("../../services/tauri", () => ({ openUrl: (url: string) => openUrl(url) }));

const { DocumentFrame } = await import("./DocumentFrame");

const ID = "0b8f5c1e-3a2d-4c6b-9e7f-1a2b3c4d5e6f";

function frameOf(container: HTMLElement): HTMLIFrameElement {
  return container.querySelector("iframe")!;
}

async function post(source: unknown, data: Record<string, unknown>) {
  await actUi(() => {
    window.dispatchEvent(
      new MessageEvent("message", {
        data: { claudetteDoc: 1, documentId: ID, version: 2, ...data },
        source: source as MessageEventSource,
        origin: "null",
      }),
    );
  });
}

function setActivation(isActive: boolean) {
  Object.defineProperty(navigator, "userActivation", {
    configurable: true,
    value: { isActive, hasBeenActive: isActive },
  });
}

// happy-dom would otherwise try to fetch the frame's URL over the network.
const happyDom = (window as unknown as { happyDOM?: { settings: { disableIframePageLoading: boolean } } })
  .happyDOM;
if (happyDom) happyDom.settings.disableIframePageLoading = true;

// With loading disabled happy-dom gives frames no window, so give each frame
// element its own stand-in: the component only compares identities.
const frameWindows = new WeakMap<HTMLIFrameElement, object>();
Object.defineProperty(HTMLIFrameElement.prototype, "contentWindow", {
  configurable: true,
  get(this: HTMLIFrameElement) {
    let w = frameWindows.get(this);
    if (!w) {
      w = { frame: true };
      frameWindows.set(this, w);
    }
    return w;
  },
});

beforeEach(() => {
  openUrl.mockClear();
  setActivation(true);
});

afterEach(async () => {
  await cleanupUi();
});

describe("DocumentFrame", () => {
  it("frames the document sandboxed, without same-origin, forms or a referrer", async () => {
    const { container } = await renderUi(<DocumentFrame documentId={ID} version={2} title="Report" />);
    const frame = frameOf(container);
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts allow-popups");
    expect(frame.getAttribute("referrerpolicy")).toBe("no-referrer");
    expect(frame.getAttribute("src")).toMatch(new RegExp(`^(claudette-doc://|http://claudette-doc\\.localhost/)${ID}/v2$`));
    expect(frame.getAttribute("title")).toBe("Report");
  });

  it("acts only on messages from its own frame", async () => {
    const onSelection = vi.fn();
    const { container } = await renderUi(
      <DocumentFrame documentId={ID} version={2} title="Report" autoHeight onSelection={onSelection} />,
    );
    const frame = frameOf(container);
    expect(frame.contentWindow).not.toBeNull();

    await post(window, { kind: "selection", quote: "forged" });
    await post({}, { kind: "height", height: 500 });
    expect(onSelection).not.toHaveBeenCalled();
    expect(frame.style.height).toBe("");

    await post(frame.contentWindow, { kind: "selection", quote: "real" });
    await post(frame.contentWindow, { kind: "height", height: 500 });
    expect(onSelection).toHaveBeenCalledWith({ quote: "real", documentId: ID, version: 2 });
    expect(frameOf(container).style.height).toBe("500px");
  });

  it("ignores a message carrying another version", async () => {
    const onSelection = vi.fn();
    const { container } = await renderUi(
      <DocumentFrame documentId={ID} version={2} title="Report" onSelection={onSelection} />,
    );
    await post(frameOf(container).contentWindow, { kind: "selection", quote: "old", version: 1 });
    expect(onSelection).not.toHaveBeenCalled();
  });

  it("opens a link only with user activation, at most once a second", async () => {
    const { container } = await renderUi(<DocumentFrame documentId={ID} version={2} title="Report" />);
    const source = frameOf(container).contentWindow;

    setActivation(false);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(openUrl).not.toHaveBeenCalled();

    setActivation(true);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    await post(source, { kind: "open-link", url: "https://example.com/again" });
    expect(openUrl).toHaveBeenCalledTimes(1);
    expect(openUrl).toHaveBeenCalledWith("https://example.com/");
  });

  it("never opens a link that fails validation", async () => {
    const { container } = await renderUi(<DocumentFrame documentId={ID} version={2} title="Report" />);
    await post(frameOf(container).contentWindow, { kind: "open-link", url: "javascript:alert(1)" });
    expect(openUrl).not.toHaveBeenCalled();
  });

  it("drops a flood of messages", async () => {
    const onSelection = vi.fn();
    const { container } = await renderUi(
      <DocumentFrame documentId={ID} version={2} title="Report" onSelection={onSelection} />,
    );
    const source = frameOf(container).contentWindow;
    await actUi(() => {
      for (let i = 0; i < 1000; i++) {
        window.dispatchEvent(
          new MessageEvent("message", {
            data: { claudetteDoc: 1, documentId: ID, version: 2, kind: "selection", quote: `q${i}` },
            source: source as MessageEventSource,
          }),
        );
      }
    });
    expect(onSelection).toHaveBeenCalledTimes(60);
  });
});
