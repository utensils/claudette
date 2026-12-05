import { AgentStatus } from "../ui/AgentStatus";
import { agentStatusStateFromKind } from "../../utils/agentStatusState";
import styles from "./SessionStatusIcon.module.css";

export type SessionStatusKind =
  | { kind: "running" }
  | { kind: "ask" }
  | { kind: "plan" }
  | { kind: "unread" }
  | { kind: "stopped" }
  | { kind: "idle" };

interface Props {
  status: SessionStatusKind;
  /** Footprint of the icon slot in px. The pixel glyph is centred inside
   *  it: 1x cells (11px glyph) below 20px, 2x cells (20px glyph) above. */
  size?: number;
  /**
   * Default true: the glyph is `aria-hidden`, as the lucide icons it
   * replaced were, so it never changes the accessible name of the tab or
   * card around it (callers that need one label the wrapper, as the
   * dashboard card does). Pass false where the glyph is the only status
   * signal to expose it as `role="img"` with the localized state name.
   */
  decorative?: boolean;
}

/**
 * Session / workspace status glyph. Renders the shared AgentStatus pixel
 * glyph (components/ui) so tabs, cards and rows read the same state the
 * same way; callers keep using the SessionStatusKind vocabulary.
 */
export function SessionStatusIcon({ status, size = 14, decorative = true }: Props) {
  return (
    <span className={styles.slot} style={{ width: size, height: size }}>
      <AgentStatus
        state={agentStatusStateFromKind(status.kind)}
        size={size >= 20 ? "2x" : "1x"}
        decorative={decorative}
      />
    </span>
  );
}
