import { useTranslation } from "react-i18next";
import { Button, LoadingLabel } from "../../../ui";
import { SettingGroup, SettingRow } from "../../SettingRow";
import { connectionLabelKey } from "../../../relay/relayModel";
import type { RelayFeatures, RelayStatus } from "../../../../types/relay";
import styles from "./RelaySettings.module.css";

const FEATURE_KEYS = {
  pipe: "relay_feature_pipe",
  invite_codes: "relay_feature_invite_codes",
  oidc: "relay_feature_oidc",
  direct_wss: "relay_feature_direct_wss",
  teams: "relay_feature_teams",
  mailbox: "relay_feature_mailbox",
  pages: "relay_feature_pages",
  push: "relay_feature_push",
} as const satisfies Partial<Record<keyof RelayFeatures, string>>;

/** What the relay offers, and the control socket. */
export function RelayStatusGroup({
  status,
  onStart,
  starting,
}: {
  status: RelayStatus;
  onStart: () => void;
  starting: boolean;
}) {
  const { t } = useTranslation("settings");
  if (status.phase === "starting") {
    return (
      <SettingGroup title={t("relay_status_group")}>
        <SettingRow label={<LoadingLabel label={t("relay_starting")} />} />
      </SettingGroup>
    );
  }
  if (status.phase === "not_started") {
    return (
      <SettingGroup title={t("relay_status_group")}>
        <SettingRow label={t("relay_not_started")}>
          <Button size="sm" onClick={onStart} disabled={starting || status.url === ""}>
            {t("relay_start")}
          </Button>
        </SettingRow>
      </SettingGroup>
    );
  }
  const relay = status.relay;
  const features = relay
    ? (Object.keys(FEATURE_KEYS) as (keyof typeof FEATURE_KEYS)[]).filter((f) => relay.features[f])
    : [];
  return (
    <SettingGroup title={t("relay_status_group")}>
      <SettingRow
        label={t("relay_status_server")}
        description={relay ? undefined : t("relay_status_unreachable")}
      >
        {relay && (
          <span className={styles.meta}>
            {relay.server_version
              ? t("relay_status_server_value", {
                  version: relay.server_version,
                  protocol: relay.version,
                })
              : t("relay_status_server_unknown", { protocol: relay.version })}
          </span>
        )}
      </SettingRow>
      {relay && (
        <SettingRow label={t("relay_status_features")}>
          <span className={styles.features}>
            {features.length === 0
              ? t("relay_features_none")
              : features.map((f) => (
                  <span key={f} className={styles.feature}>
                    {t(FEATURE_KEYS[f])}
                  </span>
                ))}
          </span>
        </SettingRow>
      )}
      {status.phase === "enrolled" && (
        <SettingRow label={t("relay_status_connection")}>
          <span className={styles.inline}>
            <span
              className={`${styles.dot} ${status.connection === "connected" && status.ready ? styles.dotOnline : ""}`}
            />
            <span className={styles.meta}>{t(connectionLabelKey(status))}</span>
          </span>
        </SettingRow>
      )}
    </SettingGroup>
  );
}
