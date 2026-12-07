import type { CSSProperties } from "react";
import { useTranslation } from "react-i18next";
import type { AgentStatusState } from "../../utils/agentStatusState";
import styles from "./AgentStatus.module.css";

export type { AgentStatusState };

export type AgentStatusSize = "1x" | "2x";

export interface AgentStatusProps {
  state: AgentStatusState;
  /** `1x` = 3px cells (rows, tabs); `2x` = 6px cells (cards, empty states). */
  size?: AgentStatusSize;
  /** Accessible name. Defaults to the localized state name ("Running", …). */
  label?: string;
  /** Hide the glyph from assistive tech (`aria-hidden`) when a nearby
   *  label already states the status. Default false: `role="img"`. */
  decorative?: boolean;
  className?: string;
  title?: string;
}

/** Cell indices in the 3×3 grid, row-major (0 1 2 / 3 4 5 / 6 7 8). */
type CellIndex = 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8;

/** The outer ring, clockwise from the top-left corner. The running snake
 *  walks this path; position in the array is the cell's step offset. */
export const RING_ORDER: readonly CellIndex[] = [0, 1, 2, 5, 8, 7, 6, 3];

/** Cells lit (full opacity) for each glyph; all seven patterns differ, so the
 *  states read in greyscale. Running shows its 3-cell snake (top row is
 *  the reduced-motion freeze frame) over the dim ring; when animating,
 *  the CSS walks the lit run around RING_ORDER. */
export const GLYPH_CELLS: Record<AgentStatusState, readonly CellIndex[]> = {
  running: [0, 1, 2], // snake (frozen frame) on a dim ring
  "needs-you": [1, 3, 4, 5, 7], // plus
  plan: [0, 3, 6, 2, 5, 8], // two bars
  done: [3, 7, 5, 2], // check
  stopped: [0, 2, 4, 6, 8], // X
  idle: [4], // single dim centre pixel
  sleeping: [0, 1, 3, 6, 7], // crescent: the ring without its right column
};

const STATE_CLASS: Record<AgentStatusState, string> = {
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
} as const satisfies Record<AgentStatusState, string>;

const CELLS: readonly CellIndex[] = [0, 1, 2, 3, 4, 5, 6, 7, 8];

/**
 * The pixel glyph for an agent's state: a 3×3 grid that reads at 9px.
 * Shape carries the meaning and colour confirms it, so all seven states are
 * distinct in greyscale. Only `running` (snake, one cell per
 * `--pulse-step`) and `needs-you` (1.6s blink) move, both in pure CSS.
 */
export function AgentStatus({
  state,
  size = "1x",
  label,
  decorative = false,
  className,
  title,
}: AgentStatusProps) {
  const { t } = useTranslation("common");
  const lit = new Set<CellIndex>(GLYPH_CELLS[state]);
  const rootClass = [
    styles.root,
    size === "2x" ? styles.size2x : styles.size1x,
    STATE_CLASS[state],
    className,
  ]
    .filter(Boolean)
    .join(" ");

  return (
    <span
      role={decorative ? undefined : "img"}
      aria-label={decorative ? undefined : (label ?? t(LABEL_KEY[state]))}
      aria-hidden={decorative || undefined}
      title={title}
      className={rootClass}
      data-state={state}
      data-size={size}
    >
      {CELLS.map((cell) => {
        const ringStep = RING_ORDER.indexOf(cell);
        const isRunningRing = state === "running" && ringStep >= 0;
        const cellClass = [
          styles.cell,
          lit.has(cell) ? styles.on : null,
          isRunningRing ? styles.ring : null,
          cell <= 2 ? styles.top : null,
        ]
          .filter(Boolean)
          .join(" ");
        const style = isRunningRing
          ? ({ "--ring-step": ringStep } as CSSProperties)
          : undefined;
        return <span key={cell} className={cellClass} style={style} data-lit={lit.has(cell) || undefined} />;
      })}
    </span>
  );
}
