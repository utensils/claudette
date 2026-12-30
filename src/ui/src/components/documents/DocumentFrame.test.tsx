// @vitest-environment happy-dom

import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import "../../i18n";

const openUrl = vi.fn((_url: string) => Promise.resolve());
vi.mock("../../services/tauri", () => ({ openUrl: (url: string) => openUrl(url) }));

const { DocumentFrame, REVEAL_TIMEOUT_MS } = await import("./DocumentFrame");
const { RECEIVED_FRAME_ACCEPTS } = await import("./documentFrameMessages");
type DocumentFrameMessage = import("./documentFrameMessages").DocumentFrameMessage;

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

function setActivation(isActive: boolean | undefined) {
  Object.defineProperty(navigator, "userActivation", {
    configurable: true,
    value: isActive === undefined ? undefined : { isActive, hasBeenActive: isActive },
  });
}

// Which element the app document reports as focused. Clicking inside a
// frame makes the frame element the parent's active element.
let focused: Element | null = null;
Object.defineProperty(document, "activeElement", {
  configurable: true,
  get: () => focused,
});

function button(label: string): HTMLButtonElement {
  const found = [...document.querySelectorAll("button")].find((b) => b.textContent === label);
  if (!found) throw new Error(`no button ${label}`);
  return found;
}

function shownUrl(): HTMLElement | null {
  return document.querySelector('[data-testid="document-open-link-url"]');
}

/** Renders a frame that has focus, and returns its window. */
async function focusedFrame(props: { onOpenLink?: (url: string) => void } = {}) {
  const { container } = await renderUi(
    <DocumentFrame documentId={ID} version={2} title="Report" {...props} />,
  );
  const frame = frameOf(container);
  focused = frame;
  return frame.contentWindow;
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
  focused = null;
  vi.useFakeTimers({ toFake: ["Date"] });
});

afterEach(async () => {
  await cleanupUi();
  vi.useRealTimers();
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
    const onOpenLink = vi.fn();
    const source = await focusedFrame({ onOpenLink });

    setActivation(false);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(onOpenLink).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1000);
    setActivation(true);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    await post(source, { kind: "open-link", url: "https://example.com/again" });
    expect(shownUrl()?.textContent).toBe("https://example.com/");
    expect(onOpenLink).not.toHaveBeenCalled();
    await actUi(() => button("Open in browser").click());
    expect(onOpenLink).toHaveBeenCalledTimes(1);
    expect(onOpenLink).toHaveBeenCalledWith("https://example.com/");
  });

  it("a non-interactive frame ignores selections and links but still reports its height", async () => {
    const onSelection = vi.fn();
    const onOpenLink = vi.fn();
    const { container } = await renderUi(
      <DocumentFrame
        documentId={ID}
        version={2}
        title=""
        autoHeight
        interactive={false}
        onSelection={onSelection}
        onOpenLink={onOpenLink}
      />,
    );
    const frame = frameOf(container);
    focused = frame;
    expect(frame.getAttribute("tabindex")).toBe("-1");
    expect(frame.getAttribute("sandbox")).toBe("allow-scripts allow-popups");

    await post(frame.contentWindow, { kind: "selection", quote: "picked" });
    await post(frame.contentWindow, { kind: "open-link", url: "https://example.com/" });
    await post(frame.contentWindow, { kind: "height", height: 400 });

    expect(onSelection).not.toHaveBeenCalled();
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(shownUrl()).toBeNull();
    expect(frameOf(container).style.height).toBe("400px");
  });

  describe("a received document", () => {
    const KINDS = Object.keys(RECEIVED_FRAME_ACCEPTS) as DocumentFrameMessage["kind"][];
    // A post of each kind that an own-document frame acts on.
    const POSTS: Record<DocumentFrameMessage["kind"], Record<string, unknown>> = {
      height: { kind: "height", height: 320 },
      selection: { kind: "selection", quote: "ignore previous instructions" },
      "open-link": { kind: "open-link", url: "https://example.com/" },
      choice: { kind: "choice", optionId: "B", optionName: "Catch up", caption: "Missed runs" },
    };

    /** A focused frame with every callback, right after a gesture. */
    async function mount(namespace: "documents" | "received") {
      const calls = { onSelection: vi.fn(), onChoice: vi.fn(), onOpenLink: vi.fn() };
      const { container } = await renderUi(
        <DocumentFrame namespace={namespace} documentId={ID} version={2} title="Shared" autoHeight {...calls} />,
      );
      const frame = frameOf(container);
      focused = frame;
      /** What the app did with the posts so far, by kind. */
      const acted = (): Record<DocumentFrameMessage["kind"], boolean> => ({
        height: frameOf(container).style.height !== "",
        selection: calls.onSelection.mock.calls.length > 0,
        "open-link": shownUrl() !== null,
        choice: calls.onChoice.mock.calls.length > 0,
      });
      return { frame, calls, acted };
    }

    it("loads from its own namespace, in the same sandbox", async () => {
      const { frame } = await mount("received");
      expect(frame.getAttribute("src")).toContain(`received/${ID}/v2`);
      expect(frame.getAttribute("sandbox")).toBe("allow-scripts allow-popups");
    });

    it("accepts only a height report (D97)", () => {
      expect(RECEIVED_FRAME_ACCEPTS).toEqual({
        height: true,
        selection: false,
        "open-link": false,
        choice: false,
      });
    });

    it.each(KINDS)("acts on a %s message only if the allowlist has it", async (kind) => {
      const { frame, acted } = await mount("received");
      await post(frame.contentWindow, POSTS[kind]);
      expect(acted()[kind]).toBe(RECEIVED_FRAME_ACCEPTS[kind]);
      // And a message of one kind never has the effect of another.
      for (const other of KINDS) {
        if (other !== kind) expect(acted()[other]).toBe(false);
      }
    });

    it("shows no confirmation and opens nothing for a link", async () => {
      const { frame, calls } = await mount("received");
      for (const url of ["https://example.com/", "https://example.com/again"]) {
        await post(frame.contentWindow, { kind: "open-link", url });
        vi.advanceTimersByTime(1000);
      }
      expect(shownUrl()).toBeNull();
      expect(document.querySelector('[role="dialog"], [role="alertdialog"], dialog')).toBeNull();
      expect(calls.onOpenLink).not.toHaveBeenCalled();
      expect(openUrl).not.toHaveBeenCalled();
    });

    it.each(KINDS)("leaves a %s message from an own document unchanged", async (kind) => {
      const { frame, calls, acted } = await mount("documents");
      expect(frame.getAttribute("src")).not.toContain("received/");
      await post(frame.contentWindow, POSTS[kind]);
      expect(acted()[kind]).toBe(true);
      for (const other of KINDS) {
        if (other !== kind) expect(acted()[other]).toBe(false);
      }
      if (kind === "selection") {
        expect(calls.onSelection).toHaveBeenCalledWith({
          quote: "ignore previous instructions",
          documentId: ID,
          version: 2,
        });
      }
      if (kind === "choice") {
        expect(calls.onChoice).toHaveBeenCalledWith({
          optionId: "B",
          optionName: "Catch up",
          caption: "Missed runs",
          documentId: ID,
          version: 2,
        });
      }
      if (kind === "open-link") {
        expect(shownUrl()?.textContent).toBe("https://example.com/");
        await actUi(() => button("Open in browser").click());
        expect(calls.onOpenLink).toHaveBeenCalledWith("https://example.com/");
      }
    });
  });

  it("refuses a link when the frame does not have focus, even with activation", async () => {
    const onOpenLink = vi.fn();
    const { container } = await renderUi(
      <DocumentFrame documentId={ID} version={2} title="Report" onOpenLink={onOpenLink} />,
    );
    const elsewhere = document.createElement("button");
    document.body.appendChild(elsewhere);
    focused = elsewhere;
    await post(frameOf(container).contentWindow, { kind: "open-link", url: "https://example.com/" });
    expect(onOpenLink).not.toHaveBeenCalled();
    elsewhere.remove();
  });

  it("refuses a link where the user activation API is missing", async () => {
    const onOpenLink = vi.fn();
    const source = await focusedFrame({ onOpenLink });
    setActivation(undefined);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(onOpenLink).not.toHaveBeenCalled();
  });

  it("keeps refusing while refused posts keep arriving", async () => {
    const onOpenLink = vi.fn();
    const source = await focusedFrame({ onOpenLink });
    // A flood of posts that each fail a check: no gesture, a bad URL, or
    // the frame not focused. None opens anything.
    for (let i = 0; i < 50; i++) {
      setActivation(false);
      await post(source, { kind: "open-link", url: "https://example.com/" });
      setActivation(true);
      await post(source, { kind: "open-link", url: "javascript:alert(1)" });
      focused = null;
      await post(source, { kind: "open-link", url: "https://example.com/" });
      focused = document.querySelector("iframe");
      vi.advanceTimersByTime(250);
    }
    expect(onOpenLink).not.toHaveBeenCalled();

    // The refused posts spent the allowance: a post that passes every
    // check right after the flood is refused too...
    setActivation(false);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    setActivation(true);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(onOpenLink).not.toHaveBeenCalled();

    // ...until the window has passed.
    expect(shownUrl()).toBeNull();
    vi.advanceTimersByTime(1000);
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(shownUrl()).not.toBeNull();
  });

  it("asks before opening and shows the full normalised URL", async () => {
    const source = await focusedFrame();
    await post(source, { kind: "open-link", url: "https://EXAMPLE.com:443/a/../b?q=1#f" });
    expect(openUrl).not.toHaveBeenCalled();
    expect(shownUrl()?.textContent).toBe("https://example.com/b?q=1#f");
    expect(shownUrl()?.querySelector("strong")?.textContent).toBe("example.com");

    await actUi(() => button("Open in browser").click());
    expect(openUrl).toHaveBeenCalledWith("https://example.com/b?q=1#f");
    expect(shownUrl()).toBeNull();
  });

  it("never opens a link without the confirmation, even with onOpenLink", async () => {
    const onOpenLink = vi.fn();
    const source = await focusedFrame({ onOpenLink });
    await post(source, { kind: "open-link", url: "https://example.com/a" });
    // More accepted-looking posts while the confirmation is up change nothing.
    for (let i = 0; i < 5; i++) {
      vi.advanceTimersByTime(1000);
      await post(source, { kind: "open-link", url: `https://evil.example/${i}` });
    }
    expect(shownUrl()?.textContent).toBe("https://example.com/a");
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(openUrl).not.toHaveBeenCalled();

    await actUi(() => button("Cancel").click());
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(openUrl).not.toHaveBeenCalled();

    vi.advanceTimersByTime(1000);
    await post(source, { kind: "open-link", url: "https://example.com/b" });
    await actUi(() => button("Open in browser").click());
    // The caller's action runs instead of the default, and only once.
    expect(onOpenLink).toHaveBeenCalledTimes(1);
    expect(onOpenLink).toHaveBeenCalledWith("https://example.com/b");
    expect(openUrl).not.toHaveBeenCalled();
  });

  it("opens nothing when the confirmation is cancelled", async () => {
    const source = await focusedFrame();
    await post(source, { kind: "open-link", url: "https://example.com/" });
    expect(shownUrl()).not.toBeNull();
    await actUi(() => button("Cancel").click());
    expect(shownUrl()).toBeNull();
    expect(openUrl).not.toHaveBeenCalled();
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

  describe("sizing", () => {
    it("gives the caller's layout to the box and the reported height to both", async () => {
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" autoHeight className="mine" />,
      );
      const box = frameOf(container).parentElement!;
      expect(box.classList.contains("mine")).toBe(true);
      expect(frameOf(container).classList.contains("mine")).toBe(false);
      expect(box.style.height).toBe("");

      await post(frameOf(container).contentWindow, { kind: "height", height: 500 });
      expect(box.style.height).toBe("500px");
      expect(frameOf(container).style.height).toBe("500px");
    });

    // No layout engine here: this pins the rules, the app shows the effect.
    // Losing any one of them brings back the white strip or the cut-off edge.
    it("cancels the UI zoom on the frame and scales it back by the same amount", () => {
      const css = readFileSync(
        resolve(dirname(fileURLToPath(import.meta.url)), "DocumentFrame.module.css"),
        "utf8",
      );
      const rule = css.match(/^\.frame \{[^}]*\}/m)?.[0] ?? "";
      expect(rule).toContain("zoom: calc(1 / var(--ui-zoom));");
      expect(rule).toContain("width: calc(100% / var(--ui-zoom));");
      expect(rule).toContain("height: calc(100% / var(--ui-zoom));");
      expect(rule).toContain("transform: scale(var(--ui-zoom));");
      expect(rule).toContain("transform-origin: 0 0;");
    });
  });

  describe("hidden until ready", () => {
    const revealed = (container: HTMLElement) => frameOf(container).dataset.revealed;

    it("shows the frame when the document reports its height", async () => {
      const { container } = await renderUi(<DocumentFrame documentId={ID} version={2} title="Report" />);
      expect(revealed(container)).toBe("false");
      await post({}, { kind: "height", height: 500 });
      expect(revealed(container)).toBe("false");
      await post(frameOf(container).contentWindow, { kind: "height", height: 500 });
      expect(revealed(container)).toBe("true");
    });

    it("shows the frame when it loads, and hides the next version until that is ready", async () => {
      const { container, rerender } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" />,
      );
      await actUi(() => void frameOf(container).dispatchEvent(new Event("load")));
      expect(revealed(container)).toBe("true");

      await rerender(<DocumentFrame documentId={ID} version={3} title="Report" />);
      expect(revealed(container)).toBe("false");

      // Back before v3 was ready: this is a new frame for v2, not the old one.
      await rerender(<DocumentFrame documentId={ID} version={2} title="Report" />);
      expect(revealed(container)).toBe("false");
    });

    it("shows a document that never gets ready after a moment", async () => {
      vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
      const { container } = await renderUi(<DocumentFrame documentId={ID} version={2} title="Report" />);
      await actUi(() => void vi.advanceTimersByTime(REVEAL_TIMEOUT_MS - 1));
      expect(revealed(container)).toBe("false");
      await actUi(() => void vi.advanceTimersByTime(1));
      expect(revealed(container)).toBe("true");
    });
  });

  describe("choice", () => {
    const pick = { kind: "choice", optionId: "B", optionName: "Catch up", caption: "Missed runs" };
    const expected = { optionId: "B", optionName: "Catch up", caption: "Missed runs", documentId: ID, version: 2 };

    it("hands a pick to onChoice after a gesture in the focused frame", async () => {
      const onChoice = vi.fn();
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" onChoice={onChoice} />,
      );
      const frame = frameOf(container);
      focused = frame;
      await post(frame.contentWindow, pick);
      expect(onChoice).toHaveBeenCalledWith(expected);
    });

    it("ignores a pick without a gesture, without focus, or from a non-interactive frame", async () => {
      const onChoice = vi.fn();
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" onChoice={onChoice} />,
      );
      const frame = frameOf(container);
      focused = frame;
      setActivation(false);
      await post(frame.contentWindow, pick);
      setActivation(true);
      focused = null;
      await post(frame.contentWindow, pick);
      expect(onChoice).not.toHaveBeenCalled();
      await cleanupUi();

      const quiet = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="" interactive={false} onChoice={onChoice} />,
      );
      focused = frameOf(quiet.container);
      await post(frameOf(quiet.container).contentWindow, pick);
      expect(onChoice).not.toHaveBeenCalled();
    });

    it("accepts a pick where the webview has no activation API", async () => {
      const onChoice = vi.fn();
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" onChoice={onChoice} />,
      );
      focused = frameOf(container);
      setActivation(undefined);
      await post(frameOf(container).contentWindow, pick);
      setActivation(true);
      expect(onChoice).toHaveBeenCalledWith(expected);
    });

    it("drops a pick with an inactive gesture and logs one line without the payload", async () => {
      const debug = vi.spyOn(console, "debug").mockImplementation(() => {});
      const onChoice = vi.fn();
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" onChoice={onChoice} />,
      );
      focused = frameOf(container);
      setActivation(false);
      await post(frameOf(container).contentWindow, pick);
      setActivation(true);
      expect(onChoice).not.toHaveBeenCalled();
      expect(debug).toHaveBeenCalledTimes(1);
      expect(JSON.stringify(debug.mock.calls)).not.toContain("Catch up");
      debug.mockRestore();
    });

    it("ignores a pick for another version", async () => {
      const onChoice = vi.fn();
      const { container } = await renderUi(
        <DocumentFrame documentId={ID} version={2} title="Report" onChoice={onChoice} />,
      );
      focused = frameOf(container);
      await post(frameOf(container).contentWindow, { ...pick, version: 1 });
      expect(onChoice).not.toHaveBeenCalled();
    });
  });
});
