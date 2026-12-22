import { useEffect, useRef } from "react";

/**
 * Asked before a move that takes the open settings section off the screen.
 * Return `true` to hold the move, and call `leave` later to carry it out.
 */
export type SettingsLeaveGuard = (leave: () => void) => boolean;

// One section is on screen at a time, so there is one guard at most.
let current: SettingsLeaveGuard | null = null;

/** Run `leave` now, unless the open section holds it. Returns whether it was held. */
export function leaveSettingsSection(leave: () => void): boolean {
  if (current?.(leave)) return true;
  leave();
  return false;
}

/**
 * Let a settings section hold a move away from it while it is mounted, for
 * example to ask about unsaved work. The store's settings actions and the
 * settings search go through `leaveSettingsSection`, so this covers them all.
 */
export function useSettingsLeaveGuard(guard: SettingsLeaveGuard) {
  const latest = useRef(guard);
  useEffect(() => {
    latest.current = guard;
  });
  useEffect(() => {
    const mine: SettingsLeaveGuard = (leave) => latest.current(leave);
    current = mine;
    return () => {
      if (current === mine) current = null;
    };
  }, []);
}
