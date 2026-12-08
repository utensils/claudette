/** Which ways a horizontally scrolling strip can still be scrolled. */
export interface ScrollEdges {
  left: boolean;
  right: boolean;
}

/** A pixel of slack, so sub-pixel layout does not leave an arrow showing at the very end. */
const EDGE_SLACK = 1;

/** Whether there is hidden content to the left and to the right of the view. */
export function scrollEdges(view: {
  scrollLeft: number;
  scrollWidth: number;
  clientWidth: number;
}): ScrollEdges {
  return {
    left: view.scrollLeft > EDGE_SLACK,
    right: view.scrollLeft + view.clientWidth < view.scrollWidth - EDGE_SLACK,
  };
}

/**
 * The scroll position that brings `item` fully into view, moving as little
 * as possible: unchanged when it is already visible. `margin` keeps it clear
 * of the faded edges (64px wide in the stylesheet), where a tab is hard to
 * read.
 */
export function scrollLeftToReveal(
  view: { scrollLeft: number; clientWidth: number },
  item: { offsetLeft: number; offsetWidth: number },
  margin = 64,
): number {
  const start = item.offsetLeft - margin;
  const end = item.offsetLeft + item.offsetWidth + margin;
  if (start < view.scrollLeft) return Math.max(0, start);
  if (end > view.scrollLeft + view.clientWidth) return end - view.clientWidth;
  return view.scrollLeft;
}

/**
 * How far an ordinary (vertical) mouse wheel should move the strip sideways,
 * so it can be scrolled without a horizontal wheel or trackpad. Zero means
 * "leave the event alone": for a gesture that is already horizontal, and at
 * either end of the strip, where the wheel should scroll the page as usual
 * instead of being swallowed.
 */
export function wheelScrollDelta(
  wheel: { deltaX: number; deltaY: number },
  edges: ScrollEdges,
): number {
  if (Math.abs(wheel.deltaX) >= Math.abs(wheel.deltaY)) return 0;
  if (wheel.deltaY < 0 && !edges.left) return 0;
  if (wheel.deltaY > 0 && !edges.right) return 0;
  return wheel.deltaY;
}
