/** Width of the side panel (`.panel` in ReviewPanel.module.css). */
export const REVIEW_PANEL_WIDTH = 340;
/** Narrowest the document gets beside the panel. */
export const REVIEW_PAGE_MIN_WIDTH = 560;

/** Whether the side panel lies over the document instead of beside it.
 *  `width` is what the document and the panel share, which does not change
 *  when the panel opens, so the answer cannot flip back and forth. `null`:
 *  not measured yet. */
export function panelOverlays(width: number | null): boolean {
  return width !== null && width < REVIEW_PAGE_MIN_WIDTH + REVIEW_PANEL_WIDTH;
}
