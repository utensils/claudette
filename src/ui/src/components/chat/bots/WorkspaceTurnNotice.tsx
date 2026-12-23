import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { Icon } from "../../ui";
import styles from "./Bots.module.css";
import { editorBlocking } from "./workspaceTurn";

/** Above the composer: why a message to the chat's agent waits in the queue. */
export function WorkspaceTurnNotice({ sessionId }: { sessionId: string }) {
  const { t } = useTranslation("chat");
  const bot = useAppStore((s) => editorBlocking(s, sessionId)?.bot ?? null);
  if (bot === null) return null;
  return (
    <p className={styles.turnNotice} role="status">
      <Icon name="sub-agent" size={14} />
      <span>{t("bot_editing_notice", { name: bot })}</span>
    </p>
  );
}
