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
}

/**
 * Session / workspace status glyph. Renders the shared AgentStatus pixel
 * glyph (components/ui) so tabs, cards and rows read the same state the
 * same way; callers keep using the SessionStatusKind vocabulary.
 */
export function SessionStatusIcon({ status, size = 14 }: Props) {
  return (
    <span className={styles.slot} style={{ width: size, height: size }}>
      <AgentStatus
        state={agentStatusStateFromKind(status.kind)}
        size={size >= 20 ? "2x" : "1x"}
      />
    </span>
  );
}
