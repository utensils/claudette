import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayForgetBinding } from "../../services/tauri";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import styles from "./People.module.css";

/**
 * A link's fingerprint blocks this person (issue 1268): the one the link
 * named next to the one their account has now, and "forget the link's
 * fingerprint" on this device. Forgetting also lifts the refusal it
 * caused, so the person is trusted on first use the next time they show.
 */
export function BindingConflict({
  accountId,
  bound,
  served,
  onForgotten,
}: {
  accountId: string;
  bound: string;
  served: string;
  onForgotten?: () => void;
}) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const forget = async () => {
    setBusy(true);
    setError(null);
    try {
      await relayForgetBinding(accountId);
      onForgotten?.();
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className={styles.warning} role="alert" data-testid="people-binding-conflict">
      <div className={styles.hint}>{t("people_binding_refused")}</div>
      <div className={styles.inline}>
        <span className={styles.hint}>{t("people_binding_link")}</span>
        <span className={styles.fingerprint}>{bound}</span>
      </div>
      <div className={styles.inline}>
        <span className={styles.hint}>{t("people_binding_served")}</span>
        <span className={styles.fingerprint}>{served}</span>
      </div>
      <div className={styles.actions}>
        <Button size="sm" variant="ghost" disabled={busy} onClick={() => void forget()}>
          {t("people_forget_link_fp")}
        </Button>
      </div>
      {error && <span className={styles.error}>{error}</span>}
    </div>
  );
}
