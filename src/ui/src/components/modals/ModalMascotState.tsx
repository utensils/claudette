import type { ReactNode } from "react";
import { Mascot, type MascotPose } from "../ui";
import styles from "./ModalMascotState.module.css";

interface ModalMascotStateProps {
  /** `working` while the modal is only a wait, `idle` when it came back empty. */
  pose: Extract<MascotPose, "working" | "idle">;
  children: ReactNode;
}

/**
 * The body of a modal that has nothing to show yet, or found nothing: the
 * 48px mascot above one line of text (a `LoadingLabel` while waiting). Used
 * by the add-repo chain (Import worktrees, MCP servers) so its waits and
 * empty results read the same way as the app's empty states.
 */
export function ModalMascotState({ pose, children }: ModalMascotStateProps) {
  return (
    <div className={styles.state}>
      <Mascot pose={pose} size={48} />
      <div className={styles.text}>{children}</div>
    </div>
  );
}
