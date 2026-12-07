import { useTranslation } from "react-i18next";

import { useEnvElapsedSeconds } from "../../hooks/useEnvElapsedSeconds";
import { formatEnvProviderName } from "../../utils/workspaceEnvironment";
import { LoadingLabel, Mascot } from "../ui";
import styles from "./ChatPanel.module.css";

interface ChatEmptyStateProps {
  workspaceEnvironmentPreparing: boolean;
  workspaceId: string | null;
}

export function ChatEmptyState({
  workspaceEnvironmentPreparing,
  workspaceId,
}: ChatEmptyStateProps) {
  const { t } = useTranslation("chat");
  const { plugin: envPlugin } = useEnvElapsedSeconds(
    workspaceEnvironmentPreparing ? workspaceId : null,
  );

  if (!workspaceEnvironmentPreparing) {
    // Idle mascot: nothing running in this chat yet (Mascot board).
    return (
      <div className={styles.empty}>
        <Mascot pose="idle" size={64} />
        <span>{t("send_message_to_start")}</span>
      </div>
    );
  }

  // Non-agent loading: the word (which env provider is running, when
  // known), then LoadingLabel's elapsed time after a second. The label is
  // static so the live region doesn't re-announce every tick, and
  // LoadingLabel owns the only live region here.
  const providerName = envPlugin ? formatEnvProviderName(envPlugin) : null;
  const title = providerName
    ? t("empty_preparing_env_with_plugin_static", {
        plugin: providerName,
      })
    : t("empty_preparing_env");

  return (
    <div className={`${styles.empty} ${styles.emptyPreparing}`}>
      {/* Working mascot: the screen is only a wait (Mascot board). */}
      <Mascot pose="working" size={64} />
      <div className={styles.emptyTitle}>
        <LoadingLabel label={title} />
      </div>
      <div className={styles.emptySub}>{t("empty_preparing_env_subtitle")}</div>
    </div>
  );
}
