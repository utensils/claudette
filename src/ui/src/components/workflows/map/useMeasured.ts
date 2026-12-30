import { useCallback, useLayoutEffect, useState } from "react";
import type { Size } from "./layout";

export interface Measured {
  /** Rendered size of each element carrying `data-measure`, by that value. */
  sizes: Map<string, Size>;
  /** The width available, or 0 when unknown. */
  width: number;
}

const same = (a: Measured, b: Measured) =>
  a.width === b.width &&
  a.sizes.size === b.sizes.size &&
  [...a.sizes].every(([key, size]) => {
    const other = b.sizes.get(key);
    return other?.w === size.w && other.h === size.h;
  });

/** Measures a container and the hidden copies inside it: on every render, and
 *  when fonts load or the container changes size. `contents` changes when the
 *  set of copies does. */
export function useMeasured(contents: unknown): [(node: HTMLElement | null) => void, Measured] {
  const [root, setRoot] = useState<HTMLElement | null>(null);
  const [measured, setMeasured] = useState<Measured>({ sizes: new Map(), width: 0 });

  const measure = useCallback(() => {
    if (!root) return;
    const sizes = new Map<string, Size>();
    for (const el of root.querySelectorAll<HTMLElement>("[data-measure]")) {
      // Both round a fraction down, which would wrap a label set to that width.
      sizes.set(el.dataset.measure!, { w: el.offsetWidth + 1, h: el.offsetHeight });
    }
    const next = { sizes, width: root.clientWidth };
    setMeasured((previous) => (same(previous, next) ? previous : next));
  }, [root]);

  // Before paint, so a first render without sizes is never seen.
  useLayoutEffect(measure);

  useLayoutEffect(() => {
    if (!root || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(root);
    for (const el of root.querySelectorAll("[data-measure]")) observer.observe(el);
    void document.fonts?.ready.then(measure);
    return () => observer.disconnect();
  }, [root, measure, contents]);

  return [setRoot, measured];
}
