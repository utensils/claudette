// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LazyFactoryView, lazyView } from "./lazyView";

(globalThis as typeof globalThis & { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let root: Root;
let container: HTMLElement;

const flush = async () => {
  await act(async () => {
    await new Promise((r) => setTimeout(r, 0));
  });
};

describe("lazy factory views", () => {
  beforeEach(() => {
    container = document.createElement("div");
    root = createRoot(container);
    vi.spyOn(console, "error").mockImplementation(() => {});
  });
  afterEach(() => {
    act(() => root.unmount());
    vi.restoreAllMocks();
  });

  it("keeps a failed chunk to its own spot, next to the chat, and retries it", async () => {
    let fail = true;
    const load = vi.fn(async () => {
      if (fail) throw new Error("chunk failed");
      return () => <p data-testid="view">board</p>;
    });
    const View = lazyView(load);
    await act(async () => {
      root.render(
        <div>
          <div data-testid="chat">chat</div>
          <LazyFactoryView views={[View]}>
            <View />
          </LazyFactoryView>
        </div>,
      );
    });
    await flush();
    await flush();
    expect(container.querySelector('[data-testid="chat"]')).not.toBeNull();
    const error = container.querySelector("[data-factory-view-error]");
    expect(error?.textContent).toContain("chunk failed");

    fail = false;
    await act(async () => {
      error!.querySelector("button")!.click();
    });
    await flush();
    await flush();
    expect(container.querySelector('[data-testid="view"]')?.textContent).toBe("board");
    expect(container.querySelector("[data-factory-view-error]")).toBeNull();
    expect(load).toHaveBeenCalledTimes(2);
  });
});
