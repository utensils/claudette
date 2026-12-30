import { useCallback, useLayoutEffect, useState } from "react";

/** An element's width, or 0 while unknown. */
export function useElementWidth(): [(node: HTMLElement | null) => void, number] {
  const [element, setElement] = useState<HTMLElement | null>(null);
  const [width, setWidth] = useState(0);
  const measure = useCallback(() => {
    if (element) setWidth(element.clientWidth);
  }, [element]);
  useLayoutEffect(measure);
  useLayoutEffect(() => {
    if (!element || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [element, measure]);
  return [setElement, width];
}
