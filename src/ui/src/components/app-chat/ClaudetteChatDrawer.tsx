import { useTranslation } from "react-i18next";
import { Surface } from "../ui";
import { ClaudetteChatBody } from "./ClaudetteChatBody";
import styles from "./ClaudetteChat.module.css";

export function ClaudetteChatDrawer() {
  const { t } = useTranslation("appChat");
  return (
    <div className={styles.drawerBackdrop}>
      <Surface
        level={3}
        shadow="lg"
        as="aside"
        className={styles.drawerPanel}
        aria-label={t("title")}
        data-testid="claudette-chat-drawer"
      >
        <ClaudetteChatBody mode="drawer" />
      </Surface>
    </div>
  );
}
