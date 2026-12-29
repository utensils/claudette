import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import type { RelayTeamDevice } from "../../types/relay";
import { Button } from "../ui";
import { relayConnectErrorText, relayConnectionId, relayErrorText, toRelayUiError } from "../relay/relayModel";
import { connectRelayContact, disconnectRelayDevice } from "../sidebar/relayConnectionActions";
import { BindingConflict } from "./BindingConflict";
import { FingerprintCompare } from "./FingerprintCompare";
import { contactBlock, type TeammateView, verifiedByHintKey, verifiedByKey } from "./peopleModel";
import styles from "./People.module.css";

/**
 * One teammate: presence, the devices they share, their account
 * fingerprint and how it was verified. Opening a shared device connects
 * through the relay; it stays disabled while their identity changed or
 * their log is refused (the core refuses it too).
 */
export function TeammateRow({ mate }: { mate: TeammateView }) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [open, setOpen] = useState(false);
  const hintId = useId();
  const activeRemoteIds = useAppStore((s) => s.activeRemoteIds);
  const connectingIds = useAppStore((s) => s.relayConnectingIds);
  const addToast = useAppStore((s) => s.addToast);
  const block = contactBlock(mate.contact);
  const contact = mate.contact;

  const connect = async (device: RelayTeamDevice) => {
    try {
      await connectRelayContact(mate.accountId, device.device_id);
    } catch (e) {
      addToast(
        t("people_connect_failed", {
          name: device.name,
          reason: relayConnectErrorText(tSettings, toRelayUiError(e)),
        }),
      );
    }
  };

  const disconnect = async (device: RelayTeamDevice) => {
    try {
      await disconnectRelayDevice(device.device_id);
    } catch (e) {
      addToast(t("remote_action_failed", { error: String(e) }));
    }
  };

  return (
    <div className={styles.person} data-testid="people-teammate">
      <div className={styles.personLine}>
        <span
          className={`${styles.presence} ${mate.online ? styles.presenceOnline : ""}`}
          aria-label={mate.online ? t("people_online") : t("people_offline")}
          role="img"
        />
        <button
          type="button"
          className={`${styles.name} ${styles.nameButton}`}
          aria-expanded={open}
          onClick={() => setOpen(!open)}
        >
          {mate.displayName}
        </button>
        {contact?.verified_by && (
          <>
            <span
              className={styles.badge}
              title={t(verifiedByHintKey(contact.verified_by))}
              aria-describedby={hintId}
              data-testid="people-verified-by"
            >
              {t(verifiedByKey(contact.verified_by))}
            </span>
            <span id={hintId} className={styles.visuallyHidden}>
              {t(verifiedByHintKey(contact.verified_by))}
            </span>
          </>
        )}
        {block === "identity_changed" && (
          <span className={styles.badge}>{t("people_identity_changed_badge")}</span>
        )}
        {block === "refused" && <span className={styles.badge}>{t("people_refused_badge")}</span>}
      </div>
      {mate.devices.map((d) => {
        const id = relayConnectionId(d.device_id);
        const active = activeRemoteIds.includes(id);
        const connecting = connectingIds.includes(d.device_id);
        const reachable = !!d.online?.connectable && block === null;
        return (
          <div key={d.device_id} className={`${styles.device} ${styles.indent}`}>
            <span className={styles.deviceName}>{d.name}</span>
            {active ? (
              <Button size="sm" variant="ghost" onClick={() => void disconnect(d)}>
                {t("people_disconnect")}
              </Button>
            ) : (
              <Button
                size="sm"
                variant="ghost"
                disabled={!reachable || connecting}
                title={
                  block === "identity_changed"
                    ? t("people_blocked_identity")
                    : block !== null
                      ? t("people_blocked_refused")
                      : !d.online
                        ? t("my_machines_offline")
                        : t("my_machines_connect", { name: d.name })
                }
                onClick={() => void connect(d)}
                data-testid="people-connect"
              >
                {connecting ? t("people_connecting") : t("people_open")}
              </Button>
            )}
          </div>
        );
      })}
      {open && (
        <div className={styles.detail}>
          {contact?.fingerprint ? (
            <>
              <div className={styles.inline}>
                <span className={styles.hint}>{t("people_fingerprint")}</span>
                <span className={styles.fingerprint} data-testid="people-fingerprint">
                  {contact.fingerprint}
                </span>
              </div>
              {block === null && contact.verified_by !== "compared" && (
                <FingerprintCompare accountId={mate.accountId} />
              )}
            </>
          ) : (
            <span className={styles.hint}>{t("people_not_verified_yet")}</span>
          )}
          {contact?.status.state === "refused" &&
            (contact.status.bound_fingerprint && contact.status.served_fingerprint ? (
              <BindingConflict
                accountId={mate.accountId}
                bound={contact.status.bound_fingerprint}
                served={contact.status.served_fingerprint}
              />
            ) : (
              <span className={styles.error}>
                {relayErrorText(tSettings, {
                  code: contact.status.code,
                  message: contact.status.message,
                })}
              </span>
            ))}
        </div>
      )}
    </div>
  );
}
