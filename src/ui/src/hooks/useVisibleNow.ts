import { useEffect, useState } from "react";
import { useAppStore } from "../stores/useAppStore";

/** How often minute-grained times are brought up to date. */
export const VISIBLE_TICK_MS = 15_000;

/** The current time for "4m" and "yesterday": ticks while `active`, stops
 *  while the window is hidden or Settings covers the page, and catches up the
 *  moment it shows again. */
export function useVisibleNow(active: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  const covered = useAppStore((s) => s.settingsOpen);
  useEffect(() => {
    if (!active || covered) return;
    let id: ReturnType<typeof setInterval> | undefined;
    const tick = () => setNow(Date.now());
    const onVisibility = () => {
      clearInterval(id);
      if (document.visibilityState !== "visible") return;
      tick();
      id = setInterval(tick, VISIBLE_TICK_MS);
    };
    onVisibility();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      clearInterval(id);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [active, covered]);
  return now;
}
