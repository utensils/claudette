import { Icon } from "../../ui";
import styles from "./Bots.module.css";
import { useTurnNotice } from "./workspaceTurn";

/** Above the composer: why a message to the chat's agent waits in the queue. */
export function WorkspaceTurnNotice({ sessionId }: { sessionId: string }) {
  const notice = useTurnNotice(sessionId);
  if (notice === null) return null;
  return (
    <p className={styles.turnNotice} role="status">
      <Icon name={notice.command ? "terminal" : "sub-agent"} size={14} />
      <span>{notice.text}</span>
    </p>
  );
}
