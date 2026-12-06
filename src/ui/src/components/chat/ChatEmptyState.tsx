import { useTranslation } from "react-i18next";

import { useEnvElapsedSeconds } from "../../hooks/useEnvElapsedSeconds";
import { formatEnvProviderName } from "../../utils/workspaceEnvironment";
import { LoadingLabel } from "../ui";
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
    return <div className={styles.empty}>{t("send_message_to_start")}</div>;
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
      <div className={styles.emptyTitle}>
        <LoadingLabel label={title} />
      </div>
      <div className={styles.emptySub}>{t("empty_preparing_env_subtitle")}</div>
    </div>
  );
}
