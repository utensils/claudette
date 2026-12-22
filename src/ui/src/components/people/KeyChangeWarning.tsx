import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayReverifyContact } from "../../services/tauri";
import type { RelayContact } from "../../types/relay";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import styles from "./People.module.css";

/**
 * A pinned teammate's identity changed (§6.7): their relay account now
 * has another root key. Connecting stays blocked (here and in the core)
 * until the user compares the new fingerprint with the person out of band
 * and types it to accept it. Nothing is accepted automatically.
 */
export function KeyChangeWarning({ contact }: { contact: RelayContact }) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  if (contact.status.state !== "identity_changed") return null;
  const { pinned_fingerprint, new_fingerprint } = contact.status;

  const accept = async () => {
    setBusy(true);
    setError(null);
    try {
      await relayReverifyContact(contact.account_id, typed);
      setTyped("");
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={styles.warning} role="alert" data-testid="people-key-change">
      <div className={styles.warningTitle}>
        {t("people_key_change_title", { name: contact.display_name })}
      </div>
      <div className={styles.hint}>{t("people_key_change_body")}</div>
      <div className={styles.compare}>
        <span className={styles.hint}>{t("people_key_change_old")}</span>
        <span className={styles.fingerprint}>{pinned_fingerprint}</span>
        <span className={styles.hint}>{t("people_key_change_new")}</span>
        <span className={styles.fingerprint} data-testid="people-new-fingerprint">
          {new_fingerprint}
        </span>
      </div>
      <label className={styles.fieldLabel} htmlFor={`rekey-${contact.account_id}`}>
        {t("people_key_change_type")}
      </label>
      <input
        id={`rekey-${contact.account_id}`}
        className={styles.input}
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        placeholder="00000 00000 00000 00000 00000 00000"
        autoComplete="off"
        spellCheck={false}
      />
      {error && <div className={styles.error}>{error}</div>}
      <div className={styles.actions}>
        <Button size="sm" variant="secondary" disabled={busy || !typed.trim()} onClick={() => void accept()}>
          {t("people_key_change_accept")}
        </Button>
      </div>
    </div>
  );
}
