import { Icon } from "../../ui";
import styles from "./Bots.module.css";
import { useTurnNotice } from "./workspaceTurn";

const ICON = { bot: "sub-agent", command: "terminal", pull_request: "pull-request" } as const;

/** Above the composer: why a message to the chat's agent waits in the queue. */
export function WorkspaceTurnNotice({ sessionId }: { sessionId: string }) {
  const notice = useTurnNotice(sessionId);
  if (notice === null) return null;
  return (
    <p className={styles.turnNotice} role="status">
      <Icon name={ICON[notice.kind]} size={14} />
      <span>{notice.text}</span>
    </p>
  );
}
