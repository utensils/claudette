import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { RefreshCw } from "lucide-react";
import { useAppStore } from "../../stores/useAppStore";
import { Modal } from "../modals/Modal";
import { AccountUsageCard } from "./AccountUsageCard";
import { ClaudeUsageCard } from "./ClaudeUsageCard";
import { visibleUsageProviders } from "./usageProviders";
import styles from "./UsagePanel.module.css";

/**
 * Usage panel: subscription quotas for every provider the user has set
 * up (Claude, plus Codex and Antigravity when enabled), independent of
 * the active chat session. Opened from the sidebar footer, the command
 * palette, `/usage`, `/config usage` and `/extra-usage`.
 */
export function UsageModal() {
  const { t } = useTranslation("settings");
  const closeModal = useAppStore((s) => s.closeModal);
  const agentBackends = useAppStore((s) => s.agentBackends);
  const alternativeBackendsEnabled = useAppStore((s) => s.alternativeBackendsEnabled);
  const codexEnabled = useAppStore((s) => s.codexEnabled);
  const [refreshToken, setRefreshToken] = useState(0);

  const providers = useMemo(
    () => visibleUsageProviders(agentBackends, alternativeBackendsEnabled, codexEnabled),
    [agentBackends, alternativeBackendsEnabled, codexEnabled],
  );

  return (
    <Modal title={t("usage_title")} onClose={closeModal} wide bodyScroll>
      <div className={styles.toolbar}>
        <span>{t("usage_panel_subtitle")}</span>
        <button
          type="button"
          className={styles.refreshBtn}
          onClick={() => setRefreshToken((n) => n + 1)}
        >
          <RefreshCw size={12} /> {t("usage_panel_refresh")}
        </button>
      </div>
      <div className={styles.providers}>
        {providers.map((provider) =>
          provider === "claude" ? (
            <ClaudeUsageCard key={provider} refreshToken={refreshToken} />
          ) : (
            <AccountUsageCard
              key={provider}
              provider={provider}
              refreshToken={refreshToken}
            />
          ),
        )}
      </div>
    </Modal>
  );
}
