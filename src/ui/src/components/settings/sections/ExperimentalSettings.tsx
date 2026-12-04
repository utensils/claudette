import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { setAppSetting } from "../../../services/tauri";
import styles from "../Settings.module.css";

export function ExperimentalSettings() {
  const { t } = useTranslation("settings");
  const claudetteMcpEnabled = useAppStore((s) => s.claudetteMcpEnabled);
  const setClaudetteMcpEnabled = useAppStore((s) => s.setClaudetteMcpEnabled);
  const [error, setError] = useState<string | null>(null);
  const handleClaudetteMcpToggle = async () => {
    const next = !claudetteMcpEnabled;
    setClaudetteMcpEnabled(next);
    try {
      setError(null);
      await setAppSetting("claudette_mcp_enabled", next ? "true" : "false");
    } catch (e) {
      setClaudetteMcpEnabled(!next); // revert optimistic update on failure
      setError(String(e));
    }
  };

  return (
    <div>
      <h2 className={styles.sectionTitle}>{t("experimental_title")}</h2>

      {error && <div className={styles.error}>{error}</div>}

      <div className={styles.settingRow} id="claudette-mcp-setting">
        <div className={styles.settingInfo}>
          <div className={styles.settingLabel}>{t("experimental_claudette_mcp")}</div>
          <div className={styles.settingDescription}>
            {t("experimental_claudette_mcp_desc")}
          </div>
        </div>
        <div className={styles.settingControl}>
          <button
            className={styles.toggle}
            role="switch"
            aria-checked={claudetteMcpEnabled}
            aria-label={t("experimental_claudette_mcp_aria")}
            data-checked={claudetteMcpEnabled}
            onClick={handleClaudetteMcpToggle}
          >
            <div className={styles.toggleKnob} />
          </button>
        </div>
      </div>

    </div>
  );
}
