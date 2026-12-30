import { useLayoutEffect, useState } from "react";

/** The width of the element `ref` is given to, in its own CSS pixels, kept
 *  up to date. `null` until measured. The element may mount late: the review
 *  view shows a loading state first. */
export function useViewWidth(): { ref: (el: HTMLElement | null) => void; width: number | null } {
  const [el, ref] = useState<HTMLElement | null>(null);
  const [width, setWidth] = useState<number | null>(null);

  useLayoutEffect(() => {
    if (el === null || typeof ResizeObserver === "undefined") return;
    // A hidden view measures 0: keep the last real width.
    const measure = () => {
      if (el.offsetWidth > 0) setWidth(el.offsetWidth);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [el]);

  return { ref, width };
}
