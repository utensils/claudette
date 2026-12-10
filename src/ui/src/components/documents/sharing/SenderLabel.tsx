import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayVerifiedBy } from "../../../types/relay";
import type { RelayReceivedDocument } from "../../../types/relayDocuments";
import { FingerprintCompare } from "../../people/FingerprintCompare";
import { KeyChangeWarning } from "../../people/KeyChangeWarning";
import { verifiedByHintKey, verifiedByKey } from "../../people/peopleModel";
import styles from "./Sharing.module.css";

/** How the sender line reads. The core decides `sender_trust` (it drops a
 *  document to `superseded` when the sender's key changed since): this is
 *  only its presentation, never this device's current trust instead. */
export type SenderTrustView =
  | { kind: "own" }
  | { kind: "verified"; by: Exclude<RelayVerifiedBy, "first_use"> }
  | { kind: "unverified" }
  | { kind: "old_key" }
  | { kind: "refused" }
  | { kind: "unpinned" };

export function senderTrustView(doc: RelayReceivedDocument): SenderTrustView {
  switch (doc.sender_trust) {
    case "own":
      return { kind: "own" };
    case "link":
    case "compared":
      return { kind: "verified", by: doc.sender_trust };
    case "superseded":
      return { kind: "old_key" };
    case "refused":
      return { kind: "refused" };
    case "unpinned":
      return { kind: "unpinned" };
    default:
      // `first_use`, or a value this build does not know: unverified.
      return { kind: "unverified" };
  }
}

/** The sender line: a name the relay supplied (never proof of who sent
 *  it), with the core's trust level. */
export function SenderLabel({ doc }: { doc: RelayReceivedDocument }) {
  const { t: tSidebar } = useTranslation("sidebar");
  const status = useAppStore((s) => s.relayStatus);
  const changed =
    !doc.from_own_account &&
    status?.teams.contacts.find((c) => c.account_id === doc.sender_account_id)?.status.state ===
      "identity_changed";
  return (
    <>
      <TrustLabel doc={doc} />
      {changed && (
        <span className={styles.badge} data-testid="received-identity-changed-badge">
          {tSidebar("people_identity_changed_badge")}
        </span>
      )}
    </>
  );
}

function TrustLabel({ doc }: { doc: RelayReceivedDocument }) {
  const { t } = useTranslation("documents");
  const { t: tSidebar } = useTranslation("sidebar");
  const trust = senderTrustView(doc);
  const name = doc.sender_name ?? t("share.unknown_person");
  switch (trust.kind) {
    case "own":
      return <span className={styles.badge}>{t("received.from_own")}</span>;
    case "verified":
      return (
        <>
          <span className={styles.badge} title={t("received.sender_hint")}>
            {t("received.from", { name })}
          </span>
          <span className={styles.badge} title={tSidebar(verifiedByHintKey(trust.by))}>
            {tSidebar(verifiedByKey(trust.by))}
          </span>
        </>
      );
    case "old_key":
      return (
        <span className={styles.badge} title={t("received.superseded")} data-testid="received-unverified">
          {t("received.from_old_key", { name })}
        </span>
      );
    case "refused":
      return (
        <span className={styles.badge} title={t("received.refused_hint")} data-testid="received-unverified">
          {t("received.from_refused", { name })}
        </span>
      );
    default:
      return (
        <span className={styles.badge} title={t("received.unverified_hint")} data-testid="received-unverified">
          {t("received.from_unverified", { name })}
        </span>
      );
  }
}

/**
 * Under an open received document: what the trust level means and what to
 * do. A first-use sender gets People's comparison (a match upgrades the
 * core's level); a teammate whose identity changed gets People's own
 * re-verification. Neither changes what the label says until the core
 * reports it.
 */
export function SenderTrustNotice({ doc }: { doc: RelayReceivedDocument }) {
  const { t } = useTranslation("documents");
  const status = useAppStore((s) => s.relayStatus);
  const refresh = useAppStore((s) => s.refreshReceivedDocuments);
  const trust = senderTrustView(doc);
  const contact = status?.teams.contacts.find((c) => c.account_id === doc.sender_account_id);
  // Checked first: a sender still `link` or `compared` in the core can have
  // an identity change pending (D93), and that must show.
  const identityChanged =
    trust.kind !== "own" && contact?.status.state === "identity_changed";
  const changed = identityChanged && contact && (
    <div data-testid="received-identity-changed">
      <div className={styles.warning} role="alert">
        {t("received.identity_changed")}
      </div>
      <KeyChangeWarning contact={contact} />
    </div>
  );
  if (trust.kind === "own") return null;
  if (trust.kind === "verified") {
    return changed ? <div className={styles.section}>{changed}</div> : null;
  }
  const comparable =
    trust.kind === "unverified" && contact?.status.state === "pinned" && !!contact.fingerprint;
  const text =
    trust.kind === "old_key"
      ? t("received.superseded")
      : trust.kind === "refused"
        ? t("received.refused_hint")
        : trust.kind === "unpinned"
          ? t("received.unpinned_hint")
          : t("received.unverified_hint");
  return (
    <div className={styles.section} data-testid="received-compare">
      <div className={trust.kind === "unverified" ? styles.note : styles.warning} role="note">
        {text}
      </div>
      {changed}
      {comparable && (
        <>
          <span className={styles.sectionTitle}>{t("received.compare_title")}</span>
          {/* A match is recorded by the core; read again to show its answer. */}
          <FingerprintCompare accountId={doc.sender_account_id} onMatch={() => void refresh()} />
        </>
      )}
    </div>
  );
}
