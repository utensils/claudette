import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayForgetBinding } from "../../services/tauri";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import styles from "./People.module.css";

/**
 * "Forget the link's fingerprint" (issue 1268, D74): the user types the
 * fingerprint the person reads out. Core acts only when it is the
 * fingerprint of the account the relay serves now, and then trusts that
 * fingerprint on this device as compared. Typing the link's fingerprint
 * when the relay serves another key changes nothing and says so.
 */
export function ForgetBindingForm({
  accountId,
  onForgotten,
}: {
  accountId: string;
  onForgotten?: () => void;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const forget = async () => {
    setBusy(true);
    setError(null);
    try {
      await relayForgetBinding(accountId, typed.trim());
      setTyped("");
      onForgotten?.();
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <input
        className={styles.input}
        value={typed}
        onChange={(e) => {
          setTyped(e.target.value);
          setError(null);
        }}
        aria-label={t("people_forget_type_label")}
        placeholder={t("people_compare_placeholder")}
        autoComplete="off"
        spellCheck={false}
        data-testid="people-forget-fingerprint"
      />
      <div className={styles.actions}>
        <Button
          size="sm"
          variant="secondary"
          disabled={busy || !typed.trim()}
          onClick={() => void forget()}
        >
          {t("people_forget_link_fp")}
        </Button>
      </div>
      {error && (
        <span className={styles.error} role="alert" data-testid="people-forget-error">
          {error}
        </span>
      )}
    </>
  );
}
