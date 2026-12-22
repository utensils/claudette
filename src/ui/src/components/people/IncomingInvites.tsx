import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayAcceptInvite, relayDeclineInvite } from "../../services/tauri";
import type {
  RelayJoinedTeam,
  RelayPendingInvite,
  RelayStatus,
  RelayUiError,
} from "../../types/relay";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import { BindingConflict } from "./BindingConflict";
import { FingerprintCompare } from "./FingerprintCompare";
import { contactOf } from "./peopleModel";
import styles from "./People.module.css";

/**
 * Invites addressed to this account. A targeted invite carries no
 * fingerprint (D66): when the inviter is already pinned their fingerprint
 * shows before accepting; otherwise it shows after, to compare with them.
 */
export function IncomingInvites({ status }: { status: RelayStatus }) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [busy, setBusy] = useState<string | null>(null);
  // The failed invite's inviter goes with the error, for "forget".
  const [error, setError] = useState<{ error: RelayUiError; inviter: string } | null>(null);
  const [joined, setJoined] = useState<RelayJoinedTeam | null>(null);
  const invites = status.teams.invites;
  if (invites.length === 0 && !joined) return null;

  const act = async (invite: RelayPendingInvite, accept: boolean) => {
    setBusy(invite.invite_id);
    setError(null);
    try {
      if (accept) setJoined(await relayAcceptInvite(invite.invite_id));
      else await relayDeclineInvite(invite.invite_id);
    } catch (e) {
      setError({ error: toRelayUiError(e), inviter: invite.inviter.account_id });
    } finally {
      setBusy(null);
    }
  };

  return (
    <div data-testid="people-invites">
      {invites.map((invite) => {
        const known = contactOf(status, invite.inviter.account_id);
        return (
          <div key={invite.invite_id} className={styles.card}>
            <div className={styles.hint}>
              {t("people_invite_from", { name: invite.inviter.display_name, team: invite.name })}
            </div>
            {known?.fingerprint ? (
              <div className={styles.inline}>
                <span className={styles.hint}>{t("people_fingerprint")}</span>
                <span className={styles.fingerprint}>{known.fingerprint}</span>
              </div>
            ) : (
              <div className={styles.hint}>{t("people_invite_unverified")}</div>
            )}
            <div className={styles.actions}>
              <Button
                size="sm"
                variant="ghost"
                disabled={busy !== null}
                onClick={() => void act(invite, false)}
              >
                {t("people_decline")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={busy !== null}
                onClick={() => void act(invite, true)}
              >
                {t("people_accept")}
              </Button>
            </div>
          </div>
        );
      })}
      {error && <div className={`${styles.error} ${styles.group}`}>{relayErrorText(tSettings, error.error)}</div>}
      {error?.error.fingerprints && (
        <BindingConflict
          accountId={error.inviter}
          bound={error.error.fingerprints.bound}
          served={error.error.fingerprints.served}
          onForgotten={() => setError(null)}
        />
      )}
      {joined && (
        <div className={styles.card} data-testid="people-joined">
          <div className={styles.hint}>
            {t("people_joined", { team: joined.name, name: joined.inviter_display_name })}
          </div>
          <div className={styles.inline}>
            <span className={styles.hint}>{t("people_fingerprint")}</span>
            <span className={styles.fingerprint}>{joined.inviter_fingerprint}</span>
          </div>
          {!joined.inviter_verified && (
            <>
              <div className={styles.hint}>{t("people_joined_compare")}</div>
              <FingerprintCompare accountId={joined.inviter_account_id} />
            </>
          )}
          <div className={styles.actions}>
            <Button size="sm" variant="ghost" onClick={() => setJoined(null)}>
              {t("people_done")}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
