import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, LoadingLabel } from "../../../ui";
import { getRelayPathStats } from "../../../../services/tauri";
import type { RelayPathStats } from "../../../../types/relay";
import { SettingGroup, SettingRow } from "../../SettingRow";
import { PATH_LABEL_KEYS, durationParts, formatBytes, formatDate } from "./relayPathStatsModel";
import styles from "./RelaySettings.module.css";

/** "Connections": which path relayed sessions ran on, counted on this
 *  machine only (issue 1130). Read when the section opens and on refresh. */
export function RelayPathStatsGroup() {
  const { t, i18n } = useTranslation("settings");
  const [stats, setStats] = useState<RelayPathStats | null>(null);
  const [failed, setFailed] = useState(false);
  const [loading, setLoading] = useState(true);

  const load = useCallback(async () => {
    setLoading(true);
    try {
      setStats(await getRelayPathStats());
      setFailed(false);
    } catch (e) {
      console.error("Failed to read the relay path counters:", e);
      setFailed(true);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const locale = i18n.language || "en";
  const duration = (ms: number) => {
    const { key, values } = durationParts(ms);
    return t(key, values);
  };
  const refresh = (
    <Button size="sm" variant="ghost" onClick={() => void load()} disabled={loading}>
      {t("relay_stats_refresh")}
    </Button>
  );
  const privacy = stats
    ? t("relay_stats_privacy", {
        days: stats.retention.days,
        max: stats.retention.max_sessions.toLocaleString(locale),
      })
    : undefined;

  // A refresh that fails keeps the totals already shown and says so
  // (their row keeps the Refresh button).
  const staleFailure =
    failed && stats ? (
      <SettingRow label={<span role="alert">{t("relay_stats_failed")}</span>} />
    ) : null;

  let body;
  if (!stats) {
    body = (
      <SettingRow label={failed ? t("relay_stats_failed") : <LoadingLabel />}>
        {failed && refresh}
      </SettingRow>
    );
  } else if (stats.sessions === 0) {
    body = (
      <SettingRow id="relay-connections" label={t("relay_stats_empty")} description={privacy}>
        {refresh}
      </SettingRow>
    );
  } else {
    const up = stats.upgrades;
    body = (
      <>
        <SettingRow
          id="relay-connections"
          label={t("relay_stats_sessions")}
          description={privacy}
        >
          <span className={styles.inline}>
            <span className={styles.meta}>
              {stats.since_ms !== null
                ? t("relay_stats_sessions_since", {
                    count: stats.sessions,
                    date: formatDate(stats.since_ms, locale),
                    host: stats.host_sessions,
                    guest: stats.guest_sessions,
                  })
                : t("relay_stats_sessions_value", {
                    count: stats.sessions,
                    host: stats.host_sessions,
                    guest: stats.guest_sessions,
                  })}
            </span>
            {refresh}
          </span>
        </SettingRow>
        {stats.paths.map((p) => (
          <SettingRow
            key={p.path}
            label={t(PATH_LABEL_KEYS[p.path])}
            description={p.path === "iroh" ? t("relay_stats_path_iroh_desc") : undefined}
          >
            <span className={styles.meta} data-path={p.path}>
              {p.sessions === 0
                ? t("relay_stats_path_none")
                : t("relay_stats_path_value", {
                    count: p.sessions,
                    time: duration(p.duration_ms),
                    received: formatBytes(p.bytes_in, locale),
                    sent: formatBytes(p.bytes_out, locale),
                  })}
            </span>
          </SettingRow>
        ))}
        <SettingRow label={t("relay_stats_upgrades")} description={t("relay_stats_upgrades_desc")}>
          <span className={styles.meta}>
            {t("relay_stats_upgrades_value", {
              offers: up.offers,
              attempts: up.attempts,
              succeeded: up.succeeded,
              failed: up.failed,
              fallbacks: up.fallbacks,
            })}
          </span>
        </SettingRow>
      </>
    );
  }

  return (
    <div data-testid="relay-path-stats">
      <SettingGroup title={t("relay_stats_group")}>
        {staleFailure}
        {body}
      </SettingGroup>
    </div>
  );
}
