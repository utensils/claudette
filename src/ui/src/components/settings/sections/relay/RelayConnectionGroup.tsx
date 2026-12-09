import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../../ui";
import { SettingGroup, SettingRow, SettingToggle } from "../../SettingRow";
import {
  setRelayDirectConnections,
  setRelayEnabled,
  setRelayUrl,
} from "../../../../services/tauri";
import type { RelayStatus } from "../../../../types/relay";
import settingsStyles from "../../Settings.module.css";
import styles from "./RelaySettings.module.css";

/** Enable switch, relay URL and the direct-connection switch. */
export function RelayConnectionGroup({
  status,
  run,
  busy,
}: {
  status: RelayStatus;
  run: (name: string, action: () => Promise<unknown>) => Promise<boolean>;
  busy: string | null;
}) {
  const { t } = useTranslation("settings");
  const [url, setUrl] = useState(status.url);
  // Follow the saved value (canonicalized by Rust) unless the user is typing.
  const [editing, setEditing] = useState(false);
  useEffect(() => {
    if (!editing) setUrl(status.url);
  }, [status.url, editing]);

  const saveUrl = async () => {
    const ok = await run("url", () => setRelayUrl(url));
    if (ok) setEditing(false);
  };

  return (
    <SettingGroup>
      <SettingRow
        id="relay-enabled"
        label={t("relay_enabled")}
        description={t("relay_enabled_desc")}
        modified={status.enabled}
      >
        <SettingToggle
          checked={status.enabled}
          label={t("relay_enabled")}
          disabled={busy === "enabled"}
          onChange={(next) => void run("enabled", () => setRelayEnabled(next))}
        />
      </SettingRow>
      <SettingRow
        id="relay-url"
        label={t("relay_url")}
        description={t("relay_url_desc")}
        modified={status.url !== ""}
      >
        <form
          className={styles.inline}
          onSubmit={(e) => {
            e.preventDefault();
            void saveUrl();
          }}
        >
          <input
            className={`${settingsStyles.input} ${styles.urlInput}`}
            type="url"
            value={url}
            placeholder={t("relay_url_placeholder")}
            aria-label={t("relay_url")}
            spellCheck={false}
            onChange={(e) => {
              setEditing(true);
              setUrl(e.target.value);
            }}
          />
          <Button
            type="submit"
            size="sm"
            disabled={busy === "url" || url.trim() === status.url}
          >
            {t("relay_url_save")}
          </Button>
        </form>
      </SettingRow>
      <SettingRow
        id="relay-direct-connections"
        label={t("relay_direct")}
        description={t("relay_direct_desc")}
        modified={!status.direct_connections}
      >
        <SettingToggle
          checked={status.direct_connections}
          label={t("relay_direct")}
          disabled={busy === "direct"}
          onChange={(next) => void run("direct", () => setRelayDirectConnections(next))}
        />
      </SettingRow>
    </SettingGroup>
  );
}
