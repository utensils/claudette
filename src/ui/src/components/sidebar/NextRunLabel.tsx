import { Icon } from "../ui";
import rowStyles from "./WorkspaceRow.module.css";

interface NextRunLabelProps {
  /** The visible words: "in 2h 14m", "Fri 10:00", "wakes Sun 06:00". */
  text: string;
  /** A sleeping row: dimmed with the row (text-faint). */
  dim?: boolean;
}

/**
 * The right edge of a workspace row that has a scheduled run: a clock glyph
 * and when. Takes the slot the elapsed time and PR tag use. Never wraps or
 * pushes the name out: it shrinks and ellipsizes before it overlaps, and the
 * full text is on the title.
 */
export function NextRunLabel({ text, dim }: NextRunLabelProps) {
  return (
    <span
      className={`${rowStyles.nextRun}${dim ? ` ${rowStyles.nextRunDim}` : ""}`}
      title={text}
      data-testid="workspace-next-run"
    >
      <Icon name="schedule" size={14} />
      <span className={rowStyles.nextRunText}>{text}</span>
    </span>
  );
}
