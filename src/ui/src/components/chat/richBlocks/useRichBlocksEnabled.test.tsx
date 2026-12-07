// @vitest-environment happy-dom

import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { useRichBlocksEnabled } from "./useRichBlocksEnabled";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const seen: boolean[] = [];

function Probe() {
  seen.push(useRichBlocksEnabled());
  return null;
}

describe("useRichBlocksEnabled", () => {
  let container: HTMLDivElement;
  let root: Root;

  beforeEach(() => {
    seen.length = 0;
    useAppStore.setState({ richBlocksEnabled: true });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("defaults to on before the setting is hydrated", () => {
    expect(useAppStore.getInitialState().richBlocksEnabled).toBe(true);
    useAppStore.setState({
      richBlocksEnabled: useAppStore.getInitialState().richBlocksEnabled,
    });
    act(() => root.render(<Probe />));
    expect(seen.at(-1)).toBe(true);
  });

  it("follows the settings slice when the toggle changes", () => {
    act(() => root.render(<Probe />));
    expect(seen.at(-1)).toBe(true);

    act(() => useAppStore.getState().setRichBlocksEnabled(false));
    expect(seen.at(-1)).toBe(false);

    act(() => useAppStore.getState().setRichBlocksEnabled(true));
    expect(seen.at(-1)).toBe(true);
  });
});
