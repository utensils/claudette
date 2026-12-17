import { Icon } from "../ui";
import rowStyles from "./WorkspaceRow.module.css";

interface NextRunLabelProps {
  /** The visible words, compact: "in 2h 14m", "Fri 10:00", "wakes Sun 06:00". */
  text: string;
  /** The same moment in full for assistive tech: "Next run Fri 10:00 AM". */
  ariaLabel: string;
  /** A sleeping row: dimmed with the row (text-faint). */
  dim?: boolean;
}

/**
 * The right edge of a workspace row that has a scheduled run: a clock glyph
 * and when (a sleeping row drops the glyph: the word "wakes" and the
 * crescent already say it, and the slot has no room to spare). Takes the slot the elapsed time and PR tag use. The text is
 * written to fit that slot at the narrowest sidebar, so it never wraps or
 * clips; the row's hover card carries the full time.
 */
export function NextRunLabel({ text, ariaLabel, dim }: NextRunLabelProps) {
  return (
    <span
      className={`${rowStyles.nextRun}${dim ? ` ${rowStyles.nextRunDim}` : ""}`}
      role="img"
      aria-label={ariaLabel}
      data-testid="workspace-next-run"
    >
      {!dim && <Icon name="schedule" size={12} />}
      <span className={rowStyles.nextRunText} aria-hidden="true">
        {text}
      </span>
    </span>
  );
}
