import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { relayShareDocument, relayWithdrawShare } from "../../../services/tauri/relayDocuments";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayStatus } from "../../../types/relay";
import type { RelayShared } from "../../../types/relayDocuments";
import { Modal } from "../../modals/Modal";
import { FingerprintCompare } from "../../people/FingerprintCompare";
import { verifiedByHintKey, verifiedByKey } from "../../people/peopleModel";
import { Button } from "../../ui";
import { ExpiryPicker } from "./ExpiryPicker";
import { ShareSends } from "./ShareSends";
import {
  canShareTo,
  defaultExpiry,
  errorCode,
  expiryChoices,
  expiryLabel,
  missedReasonKey,
  type PersonChoice,
  type PersonEligibility,
  shareErrorKey,
  type ShareChoice,
  type ShareErrorKey,
  shareOutcome,
  shareRecipients,
  shareTargetArgs,
  sharingOffered,
  type TeamChoice,
} from "./shareModel";
import styles from "./Sharing.module.css";

const BLOCK_KEYS = {
  identity_changed: "share.blocked_identity_changed",
  refused: "share.blocked_refused",
  unavailable: "share.blocked_unavailable",
} as const satisfies Partial<Record<PersonEligibility, string>>;

function sameChoice(a: ShareChoice | null, b: ShareChoice): boolean {
  if (a === null || a.kind !== b.kind) return false;
  if (a.kind === "person" && b.kind === "person") return a.accountId === b.accountId;
  if (a.kind === "team" && b.kind === "team") return a.teamId === b.teamId;
  return true;
}

/** A person's or device's name for a result line. */
function nameOf(status: RelayStatus | null, accountId: string, device: string | null): string | null {
  const person =
    status?.account?.account_id === accountId
      ? null
      : (status?.teams.contacts.find((c) => c.account_id === accountId)?.display_name ?? null);
  if (person && device) return `${person} (${device})`;
  return person ?? device;
}

/**
 * Share one document version through the relay mailbox (D76): with this
 * account's other desktops, a person, or a team. Only people confirmed by a
 * link or a comparison can be picked (D78); someone trusted on first use
 * gets the fingerprint comparison from People instead. Reads the relay
 * status live, so a comparison that matches unlocks them at once.
 */
export function ShareDialog({
  documentId,
  version,
  onClose,
}: {
  documentId: string;
  /** The version on screen. */
  version: number;
  onClose: () => void;
}) {
  const { t, i18n } = useTranslation("documents");
  const { t: tSidebar } = useTranslation("sidebar");
  const status = useAppStore((s) => s.relayStatus);
  const recipients = useMemo(() => shareRecipients(status), [status]);
  const choices = expiryChoices(status?.relay?.limits?.mailbox_max_expiry_seconds);
  const [choice, setChoice] = useState<ShareChoice | null>(null);
  const [comparing, setComparing] = useState<string | null>(null);
  const [expiry, setExpiry] = useState(() => defaultExpiry(choices));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<ShareErrorKey | null>(null);
  const [result, setResult] = useState<RelayShared | null>(null);
  const [sendsKey, setSendsKey] = useState(0);
  // `share_unconfirmed`: nothing confirmed, but an item may be live.
  const [unconfirmedSend, setUnconfirmedSend] = useState<string | null>(null);
  const [withdrawNote, setWithdrawNote] = useState<string | null>(null);
  const offered = sharingOffered(status);
  const sendable = offered && canShareTo(choice, recipients);

  const send = async () => {
    // The gate, again at the moment of sending: the status may have changed.
    if (choice === null || !canShareTo(choice, recipients) || busy) return;
    const target = shareTargetArgs(choice);
    setBusy(true);
    setError(null);
    try {
      const shared = await relayShareDocument(documentId, version, target.kind, target.id, expiry);
      setResult(shared);
      setSendsKey((k) => k + 1);
    } catch (e) {
      const code = errorCode(e);
      setError(shareErrorKey(code));
      const sendId =
        code === "share_unconfirmed" && typeof e === "object" && e !== null && "send_id" in e
          ? e.send_id
          : null;
      setUnconfirmedSend(typeof sendId === "string" ? sendId : null);
      setSendsKey((k) => k + 1);
    } finally {
      setBusy(false);
    }
  };

  const withdrawUnconfirmed = async () => {
    if (unconfirmedSend === null) return;
    setWithdrawNote(null);
    try {
      await relayWithdrawShare(unconfirmedSend);
      setUnconfirmedSend(null);
      setError(null);
      setWithdrawNote(t("share.withdrawn"));
    } catch (e) {
      setWithdrawNote(t(shareErrorKey(errorCode(e))));
    } finally {
      setSendsKey((k) => k + 1);
    }
  };

  const radio = (c: ShareChoice, enabled: boolean, label: string) => (
    <input
      type="radio"
      name="share-target"
      aria-label={label}
      checked={sameChoice(choice, c)}
      disabled={!enabled || busy}
      onChange={() => setChoice(c)}
    />
  );

  const personRow = (p: PersonChoice) => {
    const ready = p.eligibility === "ready";
    const c: ShareChoice = { kind: "person", accountId: p.accountId };
    const verified = p.contact?.verified_by ?? null;
    return (
      <div
        key={p.accountId}
        className={`${styles.choice} ${sameChoice(choice, c) ? styles.choiceSelected : ""}`}
        data-testid="share-person"
        data-eligibility={p.eligibility}
      >
        <label className={`${styles.choiceLine} ${ready ? "" : styles.choiceDisabled}`}>
          {radio(c, ready, p.displayName)}
          <span className={styles.choiceName}>{p.displayName}</span>
          {verified && (
            <span className={styles.badge} title={tSidebar(verifiedByHintKey(verified))}>
              {tSidebar(verifiedByKey(verified))}
            </span>
          )}
          {p.eligibility === "identity_changed" && (
            <span className={styles.badge}>{tSidebar("people_identity_changed_badge")}</span>
          )}
        </label>
        {p.eligibility === "compare_first" && (
          <div className={styles.choiceDetail}>
            {comparing === p.accountId ? (
              <>
                <span className={styles.hint}>
                  {t("share.compare_first_body", { name: p.displayName })}
                </span>
                <FingerprintCompare accountId={p.accountId} />
              </>
            ) : (
              <div>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => setComparing(p.accountId)}
                  data-testid="share-compare"
                >
                  {t("share.compare_first")}
                </Button>
              </div>
            )}
          </div>
        )}
        {p.eligibility !== "ready" && p.eligibility !== "compare_first" && (
          <span className={`${styles.hint} ${styles.choiceDetail}`}>
            {t(BLOCK_KEYS[p.eligibility])}
          </span>
        )}
      </div>
    );
  };

  const names = (ps: PersonChoice[]) => ps.map((p) => p.displayName).join(", ");

  const teamRow = (tc: TeamChoice) => {
    const c: ShareChoice = { kind: "team", teamId: tc.team.team_id };
    const enabled = canShareTo(c, recipients);
    return (
      <div
        key={tc.team.team_id}
        className={`${styles.choice} ${sameChoice(choice, c) ? styles.choiceSelected : ""}`}
        data-testid="share-team"
      >
        <label className={`${styles.choiceLine} ${enabled ? "" : styles.choiceDisabled}`}>
          {radio(c, enabled, tc.team.name)}
          <span className={styles.choiceName}>{tc.team.name}</span>
        </label>
        <div className={styles.choiceDetail}>
          {tc.block === "joining" && <span className={styles.hint}>{t("share.team_joining")}</span>}
          {tc.block === "refused" && <span className={styles.hint}>{t("share.team_refused")}</span>}
          {tc.block === null && tc.receiving.length > 0 && (
            <span className={styles.hint}>
              {t("share.team_receiving", { count: tc.receiving.length })}
            </span>
          )}
          {tc.block === null && tc.receiving.length === 0 && (
            <span className={styles.hint}>{t("share.team_nobody")}</span>
          )}
          {tc.needCompare.length > 0 && (
            <span className={styles.hint} data-testid="share-team-need-compare">
              {t("share.team_need_compare", { names: names(tc.needCompare) })}
            </span>
          )}
          {tc.excluded.length > 0 && (
            <span className={styles.hint}>
              {t("share.team_excluded", { names: names(tc.excluded) })}
            </span>
          )}
        </div>
      </div>
    );
  };

  const title = t("share.title");

  if (result) {
    const outcome = shareOutcome(result);
    const expires = expiryLabel(result.expires_at, Date.now(), i18n.language);
    return (
      <Modal title={title} onClose={onClose} wide>
        <div className={styles.stack} data-testid="share-result" data-outcome={outcome}>
          <div className={outcome === "none" ? styles.error : styles.hint} role="status">
            {outcome === "sent"
              ? t("share.result_sent", { count: result.sent_to.length })
              : outcome === "partial"
                ? t("share.result_partial")
                : t("share.result_none")}
          </div>
          {outcome !== "none" && result.sent_to.length > 0 && (
            <div className={styles.section}>
              <span className={styles.sectionTitle}>{t("share.sent_to")}</span>
              <ul className={styles.recipients}>
                {result.sent_to.map((r) => (
                  <li key={`${r.account_id}/${r.device_id}`}>
                    {r.own_account
                      ? r.device_name
                      : (nameOf(status, r.account_id, r.device_name) ?? r.device_name)}
                  </li>
                ))}
              </ul>
              <span className={styles.hint}>{t("share.result_sent_hint")}</span>
              <span className={styles.hint}>{t("share.relay_expires", { date: expires.date })}</span>
            </div>
          )}
          {result.missed.length > 0 && (
            <div className={styles.section}>
              <span className={styles.sectionTitle}>{t("share.missed")}</span>
              <ul className={styles.recipients}>
                {result.missed.map((m, i) => (
                  <li key={`${m.account_id}/${m.device_id ?? ""}/${i}`}>
                    {nameOf(status, m.account_id, m.device_name) ?? t("share.unknown_person")}
                    {": "}
                    {t(missedReasonKey(m.reason))}
                  </li>
                ))}
              </ul>
            </div>
          )}
          {result.missed.some((m) => m.reason === "unconfirmed") && (
            <span className={styles.hint}>{t("share.result_unconfirmed_hint")}</span>
          )}
          {result.tags_truncated && <span className={styles.hint}>{t("share.tags_truncated")}</span>}
          <ShareSends key={sendsKey} documentId={documentId} waiting={busy} />
          <div className={styles.actions}>
            <Button variant="ghost" onClick={() => setResult(null)}>
              {t("share.title")}
            </Button>
            <Button variant="secondary" onClick={onClose}>
              {t("share.close")}
            </Button>
          </div>
        </div>
      </Modal>
    );
  }

  const nobody =
    recipients.ownDesktops.length === 0 &&
    recipients.people.length === 0 &&
    recipients.teams.length === 0;

  return (
    <Modal title={title} onClose={onClose} wide>
      <div className={styles.stack} data-testid="share-dialog">
        {!offered ? (
          <span className={styles.hint}>{t("share.unavailable")}</span>
        ) : (
          <>
            <span className={styles.hint}>{t("share.version_note", { version })}</span>
            <div className={styles.section} role="radiogroup" aria-label={t("share.to_label")}>
              <span className={styles.sectionTitle}>{t("share.to_label")}</span>
              <div className={styles.choices}>
                <div
                  className={`${styles.choice} ${
                    sameChoice(choice, { kind: "own_devices" }) ? styles.choiceSelected : ""
                  }`}
                >
                  <label
                    className={`${styles.choiceLine} ${
                      recipients.ownDesktops.length > 0 ? "" : styles.choiceDisabled
                    }`}
                  >
                    {radio(
                      { kind: "own_devices" },
                      recipients.ownDesktops.length > 0,
                      t("share.own_devices"),
                    )}
                    <span className={styles.choiceName}>{t("share.own_devices")}</span>
                    <span className={styles.hint}>
                      {recipients.ownDesktops.length > 0
                        ? t("share.own_devices_count", { count: recipients.ownDesktops.length })
                        : t("share.own_devices_none")}
                    </span>
                  </label>
                </div>
                {recipients.people.length > 0 && (
                  <span className={styles.sectionTitle}>{t("share.people")}</span>
                )}
                {recipients.people.map(personRow)}
                {recipients.teams.length > 0 && (
                  <span className={styles.sectionTitle}>{t("share.teams")}</span>
                )}
                {recipients.teams.map(teamRow)}
              </div>
              {nobody && <span className={styles.hint}>{t("share.none_to_share_with")}</span>}
            </div>
            <ExpiryPicker
              label={t("share.expiry_label")}
              hint={t("share.expiry_hint")}
              choices={choices}
              value={expiry}
              onChange={setExpiry}
              disabled={busy}
            />
            <div className={styles.note}>{t("share.operator_note")}</div>
            {error && (
              <div className={styles.error} role="alert">
                {t(error)}
              </div>
            )}
            {unconfirmedSend !== null && (
              <div className={styles.actions}>
                <Button
                  size="sm"
                  variant="destructive"
                  onClick={() => void withdrawUnconfirmed()}
                  data-testid="share-withdraw-unconfirmed"
                >
                  {t("share.withdraw")}
                </Button>
              </div>
            )}
            {withdrawNote && (
              <span className={styles.hint} role="status">
                {withdrawNote}
              </span>
            )}
            <div className={styles.actions}>
              <Button variant="ghost" onClick={onClose}>
                {t("share.cancel")}
              </Button>
              <Button
                variant="primary"
                disabled={!sendable || busy}
                onClick={() => void send()}
                data-testid="share-send"
              >
                {busy ? t("share.sending") : t("share.send")}
              </Button>
            </div>
          </>
        )}
        <ShareSends key={sendsKey} documentId={documentId} waiting={busy} />
      </div>
    </Modal>
  );
}
