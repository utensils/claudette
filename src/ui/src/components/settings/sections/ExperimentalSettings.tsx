import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import { setAppSetting } from "../../../services/tauri";
import { SettingRow, SettingToggle } from "../SettingRow";
import { defaultBool, isKeyModified } from "../registry";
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

      <SettingRow
        id="claudette-mcp"
        anchorId="claudette-mcp-setting"
        label={t("experimental_claudette_mcp")}
        description={t("experimental_claudette_mcp_desc")}
        modified={isKeyModified("claudette_mcp_enabled", String(claudetteMcpEnabled))}
        onReset={() => {
          if (claudetteMcpEnabled !== defaultBool("claudette_mcp_enabled")) {
            void handleClaudetteMcpToggle();
          }
        }}
      >
        <SettingToggle
          checked={claudetteMcpEnabled}
          label={t("experimental_claudette_mcp_aria")}
          onChange={() => void handleClaudetteMcpToggle()}
        />
      </SettingRow>

    </div>
  );
}
