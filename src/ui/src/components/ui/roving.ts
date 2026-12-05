/**
 * Keyboard focus movement for one-dimensional widgets (radio groups,
 * segmented controls, menus). Returns the index to move to, or null when
 * the key isn't a navigation key or nothing is enabled. Wraps around and
 * skips disabled entries.
 */
export function nextRovingIndex(
  key: string,
  current: number,
  disabled: readonly boolean[],
  orientation: "horizontal" | "vertical" | "both" = "both",
): number | null {
  const count = disabled.length;
  if (count === 0 || disabled.every(Boolean)) return null;

  const forward =
    (orientation !== "vertical" && key === "ArrowRight") ||
    (orientation !== "horizontal" && key === "ArrowDown");
  const backward =
    (orientation !== "vertical" && key === "ArrowLeft") ||
    (orientation !== "horizontal" && key === "ArrowUp");

  const firstEnabled = () => disabled.findIndex((d) => !d);
  const lastEnabled = () => {
    for (let i = count - 1; i >= 0; i--) if (!disabled[i]) return i;
    return -1;
  };

  if (key === "Home") return firstEnabled();
  if (key === "End") return lastEnabled();
  if (!forward && !backward) return null;

  const step = forward ? 1 : -1;
  // Start from -1 / count when nothing is current so the first press
  // lands on the first / last enabled entry.
  let i = current < 0 || current >= count ? (forward ? -1 : count) : current;
  for (let n = 0; n < count; n++) {
    i = (i + step + count) % count;
    if (!disabled[i]) return i;
  }
  return null;
}
