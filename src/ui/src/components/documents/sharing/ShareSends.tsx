import { useCallback, useEffect, useState } from "react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { relayListShares, relayWithdrawShare } from "../../../services/tauri/relayDocuments";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayStatus } from "../../../types/relay";
import type { RelaySendView, RelaySharesList } from "../../../types/relayDocuments";
import { Button, LoadingLabel } from "../../ui";
import { errorCode, expiryLabel, shareErrorKey, type ShareErrorKey } from "./shareModel";
import styles from "./Sharing.module.css";

function targetText(
  send: RelaySendView,
  status: RelayStatus | null,
  t: TFunction<"documents">,
): string {
  switch (send.target.kind) {
    case "own_devices":
      return t("share.send_to_own_devices", { version: send.version });
    case "person": {
      const id = send.target.account_id;
      const name =
        status?.teams.contacts.find((c) => c.account_id === id)?.display_name ??
        t("share.unknown_person");
      return t("share.send_to_person", { version: send.version, name });
    }
    case "team": {
      const id = send.target.team_id;
      const name =
        status?.teams.teams.find((x) => x.team_id === id)?.name ?? t("share.unknown_person");
      return t("share.send_to_team", { version: send.version, name });
    }
  }
}

const STATE_KEYS = {
  posted: "share.send_state_posted",
  unconfirmed: "share.send_state_unconfirmed",
  withdrawn: "share.send_state_withdrawn",
  failed: "share.send_state_failed",
} as const;

/** This document's sends from this device, with Withdraw. The list can
 *  wait behind a share in flight: it shows as loading, or as waiting while
 *  this dialog's own share runs (`waiting`), and never blocks the dialog. */
export function ShareSends({ documentId, waiting = false }: { documentId: string; waiting?: boolean }) {
  const { t, i18n } = useTranslation("documents");
  const status = useAppStore((s) => s.relayStatus);
  const [list, setList] = useState<RelaySharesList | null>(null);
  const [loadError, setLoadError] = useState<ShareErrorKey | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [message, setMessage] = useState<string | null>(null);

  const load = useCallback(() => {
    let cancelled = false;
    setLoadError(null);
    relayListShares().then(
      (l) => {
        if (!cancelled) setList(l);
      },
      (e) => {
        if (!cancelled) setLoadError(shareErrorKey(errorCode(e)));
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => load(), [load]);

  const withdraw = async (sendId: string) => {
    setBusy(sendId);
    setMessage(null);
    try {
      await relayWithdrawShare(sendId);
      setMessage(t("share.withdrawn"));
      load();
    } catch (e) {
      setMessage(t(shareErrorKey(errorCode(e))));
    } finally {
      setBusy(null);
      setConfirming(null);
    }
  };

  if (list !== null && !list.available && list.sends.length === 0) return null;
  const sends = list?.sends.filter((s) => s.document_id === documentId) ?? [];

  return (
    <div className={styles.section} data-testid="share-sends">
      <span className={styles.sectionTitle}>{t("share.sends_title")}</span>
      {list === null && loadError === null && <LoadingLabel />}
      {waiting && list !== null && <span className={styles.hint}>{t("share.sends_waiting")}</span>}
      {loadError && <span className={styles.error}>{t(loadError)}</span>}
      {list !== null && sends.length === 0 && (
        <span className={styles.hint}>{t("share.sends_empty")}</span>
      )}
      {list !== null && list.available && !list.synced && sends.length > 0 && (
        <span className={styles.hint}>{t("share.sends_unsynced")}</span>
      )}
      {sends.length > 0 && (
        <ul className={styles.list}>
          {sends.map((s) => {
            const expiry = expiryLabel(s.expires_at, Date.now(), i18n.language);
            const stateKey = STATE_KEYS[s.state as keyof typeof STATE_KEYS];
            return (
              <li key={s.send_id} className={styles.row}>
                <div className={styles.rowMain}>
                  <span>{targetText(s, status, t)}</span>
                  <span className={s.state === "unconfirmed" ? styles.error : styles.rowMeta}>
                    {stateKey ? t(stateKey) : s.state}
                    {s.state === "posted" && (
                      <>
                        {" · "}
                        {t("share.relay_expires", { date: expiry.date })}
                      </>
                    )}
                    {s.state === "posted" && s.pending_devices !== null && s.pending_devices > 0 && (
                      <>
                        {" · "}
                        {t("share.pending_devices", { count: s.pending_devices })}
                      </>
                    )}
                  </span>
                  {confirming === s.send_id && (
                    <div className={styles.warning} role="alert">
                      <span>{t("share.withdraw_confirm")}</span>
                      <div className={styles.actions}>
                        <Button size="sm" variant="ghost" onClick={() => setConfirming(null)}>
                          {t("share.cancel")}
                        </Button>
                        <Button
                          size="sm"
                          variant="destructive"
                          disabled={busy !== null}
                          onClick={() => void withdraw(s.send_id)}
                          data-testid="share-withdraw-confirm"
                        >
                          {t("share.withdraw")}
                        </Button>
                      </div>
                    </div>
                  )}
                </div>
                {(s.state === "posted" || s.state === "unconfirmed") && confirming !== s.send_id && (
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy !== null}
                    onClick={() => setConfirming(s.send_id)}
                  >
                    {t("share.withdraw")}
                  </Button>
                )}
              </li>
            );
          })}
        </ul>
      )}
      {message && (
        <span className={styles.hint} role="status">
          {message}
        </span>
      )}
    </div>
  );
}
