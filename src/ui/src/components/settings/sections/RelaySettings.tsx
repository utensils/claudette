import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../ui";
import { clearRelayError, startRelay } from "../../../services/tauri";
import { useRelayStatus } from "../../../hooks/useRelayStatus";
import { relayErrorText } from "../../relay/relayModel";
import type { RelayUiError } from "../../../types/relay";
import { RelayAccount } from "./relay/RelayAccount";
import { RelayConnectionGroup } from "./relay/RelayConnectionGroup";
import { RelaySignIn } from "./relay/RelaySignIn";
import { RelayStatusGroup } from "./relay/RelayStatusGroup";
import { useRelayAction } from "./relay/useRelayAction";
import settingsStyles from "../Settings.module.css";
import styles from "./relay/RelaySettings.module.css";

/** Settings > System > Relay. */
export function RelaySettings() {
  const { t } = useTranslation("settings");
  const status = useRelayStatus();
  const { busy, error, run, clear } = useRelayAction();

  // Opening this section with the relay on starts its client (keychain,
  // network): a user action, never launch (D52). Once per visit.
  const tried = useRef(false);
  useEffect(() => {
    if (tried.current || !status) return;
    if (status.enabled && status.url !== "" && status.phase === "not_started") {
      tried.current = true;
      void run("start", startRelay);
    }
  }, [status, run]);

  if (!status) return <h2 className={settingsStyles.sectionTitle}>{t("relay_title")}</h2>;

  const shown: RelayUiError | null = error ?? status.error;
  const dismiss = () => {
    clear();
    void clearRelayError();
  };
  const signingIn = ["signed_out", "signing_in", "awaiting_approval", "confirm_account"].includes(status.phase);

  return (
    <div data-testid="relay-settings" data-phase={status.phase}>
      <h2 className={settingsStyles.sectionTitle}>{t("relay_title")}</h2>
      <p className={settingsStyles.sectionDescription}>{t("relay_desc")}</p>

      {shown && (
        <div className={styles.banner} role="alert">
          <span>{relayErrorText(t, shown)}</span>
          <Button size="sm" variant="ghost" onClick={dismiss}>
            {t("relay_dismiss")}
          </Button>
        </div>
      )}
      {status.log_problem && (
        <div className={`${styles.banner} ${styles.warning}`} role="status">
          <span>
            <span className={styles.bannerTitle}>{t("relay_log_problem_title")}</span>{" "}
            {relayErrorText(t, status.log_problem)}
          </span>
        </div>
      )}

      <RelayConnectionGroup status={status} run={run} busy={busy} />
      {status.enabled && (
        <RelayStatusGroup
          status={status}
          starting={busy === "start"}
          onStart={() => void run("start", startRelay)}
        />
      )}
      {status.enabled && signingIn && <RelaySignIn status={status} run={run} busy={busy} />}
      {status.enabled && status.phase === "enrolled" && (
        <RelayAccount status={status} run={run} busy={busy} />
      )}
    </div>
  );
}
