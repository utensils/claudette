import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../ui";
import { clearRelayError, relayRefreshTeams, startRelay } from "../../../services/tauri";
import { useRelayStatus } from "../../../hooks/useRelayStatus";
import { relayErrorText, relayLogProblemText } from "../../relay/relayModel";
import type { RelayUiError } from "../../../types/relay";
import { SettingGroup } from "../SettingRow";
import { RelayAccount } from "./relay/RelayAccount";
import { RelayAttributionGroup } from "./relay/RelayAttributionGroup";
import { RelayPathStatsGroup } from "./relay/RelayPathStatsGroup";
import { RelayRemoveHere } from "./relay/RelayRemoveHere";
import { RelayConnectionGroup } from "./relay/RelayConnectionGroup";
import { RelaySignIn } from "./relay/RelaySignIn";
import { RelayStatusGroup } from "./relay/RelayStatusGroup";
import { RelayUnconfirmedTeams } from "./relay/RelayUnconfirmedTeams";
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

  // A team made on another computer is only learned of by asking. Once per
  // visit, and only of a client that already runs: one that starts asks itself.
  const phase = status?.enabled ? status.phase : null;
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current || phase === null || phase === "off") return;
    asked.current = true;
    if (phase === "enrolled") void relayRefreshTeams().catch(() => undefined);
  }, [phase]);

  if (!status) return <h2 className={settingsStyles.sectionTitle}>{t("relay_title")}</h2>;

  const shown: RelayUiError | null = error ?? status.error;
  const dismiss = () => {
    clear();
    void clearRelayError();
  };
  const enrolled = status.enabled && status.phase === "enrolled";
  // The Account group carries the removal row; without it (relay off,
  // client not running, pin not loaded) own data still gets one.
  const accountShown = enrolled && status.account !== null;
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
          <div>
            <span className={styles.bannerTitle}>{t("relay_log_problem_title")}</span>{" "}
            {relayLogProblemText(t, status.log_problem)}
            {status.log_problem.identity && (
              <dl className={styles.identities} data-testid="relay-identities">
                <dt>{t("relay_identity_pinned")}</dt>
                <dd>{status.log_problem.identity.pinned}</dd>
                <dt>{t("relay_identity_presented")}</dt>
                <dd>{status.log_problem.identity.presented}</dd>
              </dl>
            )}
          </div>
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
      {enrolled && <RelayUnconfirmedTeams teams={status.teams} run={run} busy={busy} />}
      {enrolled && <RelayAccount status={status} run={run} busy={busy} />}
      {status.local_account && !accountShown && (
        <SettingGroup title={t("relay_this_device_group")}>
          <RelayRemoveHere run={run} busy={busy} reason={status.removal_offer} />
        </SettingGroup>
      )}
      <RelayAttributionGroup />
      <RelayPathStatsGroup />
    </div>
  );
}
