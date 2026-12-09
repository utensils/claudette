/** Narrowest the document pane gets beside the chat. */
export const DOCUMENT_PANE_MIN_WIDTH = 320;
/** Narrowest the chat (or diff, file or terminal view) gets beside the pane. */
export const CENTER_MIN_WIDTH = 480;

export type DocumentPaneLayout =
  /** Beside the center view, `width` pixels wide; the resize handle may go
   *  up to `max`. */
  | { mode: "side"; width: number; max: number }
  /** Too narrow for both: the pane covers the center view, with a back
   *  control. */
  | { mode: "full" };

/**
 * How the pane is laid out. `combined` is the width the center view and the
 * pane share (the center's width plus the pane's in-flow width), which does
 * not change when the mode flips, so the decision cannot oscillate. `null`
 * means not measured yet. `desired` is the width the user last chose.
 */
export function computePaneLayout(combined: number | null, desired: number): DocumentPaneLayout {
  if (combined === null) {
    return { mode: "side", width: Math.max(DOCUMENT_PANE_MIN_WIDTH, desired), max: Infinity };
  }
  if (combined < DOCUMENT_PANE_MIN_WIDTH + CENTER_MIN_WIDTH) return { mode: "full" };
  const max = combined - CENTER_MIN_WIDTH;
  return {
    mode: "side",
    width: Math.min(max, Math.max(DOCUMENT_PANE_MIN_WIDTH, desired)),
    max,
  };
}
