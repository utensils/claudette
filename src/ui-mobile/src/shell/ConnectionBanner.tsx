import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Card, Chip, PillButton, PillRow } from "../design";
import { errorMessage, relayDeviceId, useConnectionStatus, useInbox, useMobileClient, useStore, type SessionEndReason } from "../client";
import styles from "./ConnectionBanner.module.css";
import { longAgo, useNow } from "./time";

export interface ConnectionBannerProps {
  connectionId: string;
  /** The machine's name, for the sentence. */
  name: string;
  /** Leave this machine and pair again (auth failures). */
  onPairAgain: () => void;
  /** When the screen's own data last arrived (Unix ms), or null if it has none; the Inbox's time by default. */
  updatedAt?: number | null;
}

const ENDED = {
  device_revoked: "ended_device_revoked",
  access_revoked: "ended_access_revoked",
  device_log_rollback: "ended_device_log_rollback",
  device_log_unavailable: "ended_device_log_unavailable",
  ended_by_host: "ended_ended_by_host",
  connection_lost: "ended_connection_lost",
} as const satisfies Record<SessionEndReason, string>;

/**
 * What the link is doing, when it is not simply up: connecting, reconnecting,
 * offline with the time the kept data was last updated, refused, or (a
 * relayed session) ended and why. Renders nothing while connected. A screen shows it above content it keeps.
 */
export function ConnectionBanner({ connectionId, name, onPairAgain, updatedAt: screenUpdatedAt }: ConnectionBannerProps) {
  const { t } = useTranslation("shell");
  const client = useMobileClient();
  const status = useConnectionStatus(connectionId);
  const inboxUpdatedAt = useInbox(connectionId).updatedAt;
  const updatedAt = screenUpdatedAt === undefined ? inboxUpdatedAt : screenUpdatedAt;
  const now = useNow();
  // Kept by the client: another tab's banner must not offer a second open.
  const reopening = useStore(client.opening, (all) => connectionId in all);
  const [failure, setFailure] = useState<string | null>(null);
  // A connection the client has not heard of yet is connecting.
  const state = status?.state ?? "connecting";
  if (state === "connected") return null;

  // A screen that passes its own time (even null: nothing loaded) is not given the link's time instead.
  const lastUpdated = screenUpdatedAt === undefined ? (updatedAt ?? status?.last_data_at ?? null) : updatedAt;
  const updated = lastUpdated === null ? t("banner_last_updated_never") : t("banner_last_updated", { when: longAgo(t, lastUpdated, now) });

  let chip: "warn" | "bad" = "warn";
  let text = t("banner_connecting", { name });
  switch (state) {
    case "connecting":
      text = t("banner_connecting", { name });
      break;
    case "reconnecting":
      text =
        status?.state === "reconnecting" && status.attempt > 1
          ? t("banner_reconnecting_attempt", { name, attempt: status.attempt })
          : t("banner_reconnecting", { name });
      break;
    case "offline":
      text = t("banner_offline", { name });
      break;
    case "auth_failed": {
      chip = "bad";
      const reason = status?.state === "auth_failed" ? status.reason : null;
      text =
        reason === "certificate_changed"
          ? t("banner_auth_certificate", { name })
          : reason === "credentials_missing"
            ? t("banner_auth_credentials", { name })
            : reason === "rejected"
              ? t("banner_auth_rejected", { name })
              : t("banner_auth_unknown", { name });
      break;
    }
    case "ended": {
      chip = "bad";
      const reason = status?.state === "ended" ? status.reason : null;
      text = t(reason === null ? "ended_unknown" : ENDED[reason], { name });
      break;
    }
  }

  const deviceId = state === "ended" ? relayDeviceId(connectionId) : null;
  const reopen = async (device: string) => {
    setFailure(null);
    try {
      await client.connectRelayed(device);
    } catch (e) {
      setFailure(errorMessage(e));
    }
  };

  return (
    <Card as="section" className={styles.banner}>
      <div className={styles.text} role="status">
        <Chip variant={chip} icon={chip === "bad" ? "warning" : "ci-running"}>
          {t(`banner_state_${state}`)}
        </Chip>
        <span className={styles.message}>{text}</span>
        {state !== "auth_failed" && state !== "connecting" ? <span className={styles.updated}>{updated}</span> : null}
      </div>
      {state === "auth_failed" ? (
        <PillRow>
          <PillButton label={t("banner_pair_again")} onPress={onPairAgain} />
        </PillRow>
      ) : state === "offline" ? (
        <PillRow>
          <PillButton label={t("banner_retry")} variant="ghost" onPress={() => void client.command("resume_connections").catch(() => undefined)} />
        </PillRow>
      ) : deviceId !== null ? (
        <>
          {failure ? (
            <p role="alert" className={styles.updated}>
              {failure}
            </p>
          ) : null}
          <PillRow>
            <PillButton label={t("banner_connect_again")} disabled={reopening} onPress={() => void reopen(deviceId)} />
          </PillRow>
        </>
      ) : null}
    </Card>
  );
}
