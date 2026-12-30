import { useTranslation } from "react-i18next";
import { cx } from "./cx";
import styles from "./StatusGlyph.module.css";

/** The seven agent states, named as the desktop's `AgentStatus` names them. */
export type StatusGlyphState =
  | "running"
  | "needs-you"
  | "plan"
  | "done"
  | "stopped"
  | "idle"
  | "sleeping";

/** `sm` = 3pt cells (nav bars, chat headers); `lg` = 5pt cells (rows, cards). */
export type StatusGlyphSize = "sm" | "lg";

export interface StatusGlyphProps {
  state: StatusGlyphState;
  size?: StatusGlyphSize;
  /** Accessible name. Defaults to the localized state name ("Running", ...). */
  label?: string;
  /** Hide from assistive tech when a nearby label already states the status. */
  decorative?: boolean;
  className?: string;
}

/** Cell indices in the 3x3 grid, row-major (0 1 2 / 3 4 5 / 6 7 8). */
type CellIndex = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8;

/** The outer ring, clockwise from the top-left corner (the running snake's path).
 *  Copied from the desktop's `AgentStatusGlyph.tsx`; `StatusGlyph.drift.test.ts`
 *  fails when the two differ. */
export const RING_ORDER: readonly CellIndex[] = [0, 1, 2, 5, 8, 7, 6, 3];

/** Cells lit for each state. Copied from the desktop; drift-tested. */
export const GLYPH_CELLS: Record<StatusGlyphState, readonly CellIndex[]> = {
  running: [0, 1, 2], // snake (frozen frame) on a dim ring
  "needs-you": [1, 3, 4, 5, 7], // plus
  plan: [0, 3, 6, 2, 5, 8], // two bars
  done: [3, 7, 5, 2], // check
  stopped: [0, 2, 4, 6, 8], // X
  idle: [4], // single dim centre pixel
  sleeping: [0, 1, 3, 6, 7], // crescent
};

const STATE_CLASS: Record<StatusGlyphState, string> = {
  running: styles.running,
  "needs-you": styles.needsYou,
  plan: styles.plan,
  done: styles.done,
  stopped: styles.stopped,
  idle: styles.idle,
  sleeping: styles.sleeping,
};

const LABEL_KEY = {
  running: "agent_status_running",
  "needs-you": "agent_status_needs_you",
  plan: "agent_status_plan",
  done: "agent_status_done",
  stopped: "agent_status_stopped",
  idle: "agent_status_idle",
  sleeping: "agent_status_sleeping",
} as const satisfies Record<StatusGlyphState, string>;

const CELLS: readonly CellIndex[] = [0, 1, 2, 3, 4, 5, 6, 7, 8];

/**
 * The pixel glyph for an agent's state: a 3x3 grid. Shape carries the meaning
 * and colour confirms it, so all seven states differ in greyscale. Only
 * `running` (snake) and `needs-you` (blink) move, in CSS, and both hold still
 * under reduced motion.
 */
export function StatusGlyph({
  state,
  size = "lg",
  label,
  decorative = false,
  className,
}: StatusGlyphProps) {
  const { t } = useTranslation("common");
  const lit = new Set<CellIndex>(GLYPH_CELLS[state]);
  return (
    <span
      role={decorative ? undefined : "img"}
      aria-label={decorative ? undefined : (label ?? t(LABEL_KEY[state]))}
      aria-hidden={decorative || undefined}
      className={cx(styles.root, size === "lg" ? styles.sizeLg : styles.sizeSm, STATE_CLASS[state], className)}
      data-state={state}
      data-size={size}
    >
      {CELLS.map((cell) => {
        const ringStep = RING_ORDER.indexOf(cell);
        const isRunningRing = state === "running" && ringStep >= 0;
        return (
          <span
            key={cell}
            className={cx(
              styles.cell,
              lit.has(cell) && styles.on,
              isRunningRing && styles.ring,
              cell <= 2 && styles.top,
            )}
            style={isRunningRing ? { ["--ring-step" as string]: ringStep } : undefined}
            data-lit={lit.has(cell) || undefined}
          />
        );
      })}
    </span>
  );
}
