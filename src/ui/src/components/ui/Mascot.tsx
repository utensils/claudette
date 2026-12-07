import idleUrl from "./mascot/mascot-idle.svg";
import workingUrl from "./mascot/mascot-working.svg";
import doneUrl from "./mascot/mascot-done.svg";
import needsYouUrl from "./mascot/mascot-needs-you.svg";
import offlineUrl from "./mascot/mascot-offline.svg";
import styles from "./Mascot.module.css";

/**
 * The five mascot poses from the design system (Mascot board). Each SVG
 * carries its own animation and honours prefers-reduced-motion, so the
 * component is a plain <img>.
 *
 * - idle: nothing running (empty workspaces, first run, a quiet dashboard)
 * - working: an agent is running
 * - done: a session finished with work to review
 * - needs-you: an agent is waiting on an answer
 * - offline: lost connection to a remote machine, or the app is paused
 */
export type MascotPose = "idle" | "working" | "done" | "needs-you" | "offline";

/** 32px is the floor: below it the eyes merge and the poses look alike. */
export type MascotSize = 32 | 48 | 64 | 96;

export const MASCOT_POSES: readonly MascotPose[] = [
  "idle",
  "working",
  "done",
  "needs-you",
  "offline",
];

const SRC: Record<MascotPose, string> = {
  idle: idleUrl,
  working: workingUrl,
  done: doneUrl,
  "needs-you": needsYouUrl,
  offline: offlineUrl,
};

// The artwork's viewBox is 1024 × 820.
const ASPECT = 820 / 1024;

export interface MascotProps {
  pose: MascotPose;
  /** Width in px. Defaults to 64. */
  size?: MascotSize;
  /** Accessible name. Omit when nearby text already says the same thing. */
  label?: string;
  className?: string;
}

export function Mascot({ pose, size = 64, label, className }: MascotProps) {
  return (
    <img
      src={SRC[pose]}
      width={size}
      height={Math.round(size * ASPECT)}
      alt={label ?? ""}
      aria-hidden={label ? undefined : true}
      draggable={false}
      data-pose={pose}
      className={className ? `${styles.mascot} ${className}` : styles.mascot}
    />
  );
}
