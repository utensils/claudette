import { useTranslation } from "react-i18next";
import { ForgetBindingForm } from "./ForgetBindingForm";
import styles from "./People.module.css";

/**
 * A link's fingerprint blocks this person (issue 1268): the fingerprint
 * the link named next to the one the relay serves now, and a typed
 * "forget" (D74). Only the fingerprint the person reads out, when it is
 * the served one, makes this device trust them.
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
      <ForgetBindingForm accountId={accountId} onForgotten={onForgotten} />
    </div>
  );
}
