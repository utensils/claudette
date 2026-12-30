/** Marks a subagent's card with the worker it belongs to: its run id, or the
 *  launching tool call when the run is not known yet. */
export const CONTROL_WORKER_ATTRIBUTE = "data-subagent-control";

/** Scroll to and focus the card a waiting subagent needs answered. `false`
 *  when no card on screen belongs to any of `workerIds`. */
export function focusSubagentControl(workerIds: readonly (string | null | undefined)[]): boolean {
  const cards = document.querySelectorAll<HTMLElement>(`[${CONTROL_WORKER_ATTRIBUTE}]`);
  for (const card of cards) {
    if (!workerIds.includes(card.getAttribute(CONTROL_WORKER_ATTRIBUTE))) continue;
    card.scrollIntoView({ block: "nearest", behavior: "smooth" });
    card.focus({ preventScroll: true });
    return true;
  }
  return false;
}
