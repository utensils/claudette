import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getAppSetting, setAppSetting } from "../../../../services/tauri";
import { SettingGroup, SettingRow, SettingToggle } from "../../SettingRow";

/** The setting key (Rust `claudette::attribution::AGENT_CONTEXT_SETTING`).
 *  Its `relay_` prefix keeps every remote caller from writing it. */
export const NAME_AUTHORS_SETTING = "relay_name_authors_for_agent";

/** "Tell the agent who sent each message". Off by default. */
export function RelayAttributionGroup() {
  const { t } = useTranslation("settings");
  const [enabled, setEnabled] = useState(false);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    let active = true;
    getAppSetting(NAME_AUTHORS_SETTING)
      .then((v) => {
        if (active) setEnabled(v === "true");
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, []);

  const change = async (next: boolean) => {
    setSaving(true);
    try {
      await setAppSetting(NAME_AUTHORS_SETTING, next ? "true" : "false");
      setEnabled(next);
    } catch (e) {
      console.error("Failed to save the author setting:", e);
    } finally {
      setSaving(false);
    }
  };

  return (
    <SettingGroup title={t("relay_attribution_group")}>
      <SettingRow
        id="relay-name-authors"
        label={t("relay_name_authors")}
        description={t("relay_name_authors_desc")}
        modified={enabled}
      >
        <SettingToggle
          checked={enabled}
          label={t("relay_name_authors")}
          disabled={saving}
          onChange={(next) => void change(next)}
        />
      </SettingRow>
    </SettingGroup>
  );
}
