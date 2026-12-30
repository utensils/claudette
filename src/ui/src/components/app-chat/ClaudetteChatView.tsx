import { ClaudetteChatBody } from "./ClaudetteChatBody";
import styles from "./ClaudetteChat.module.css";

export function ClaudetteChatView() {
  return (
    <section className={styles.viewRoot} data-testid="claudette-chat-view">
      <ClaudetteChatBody mode="view" />
    </section>
  );
}
