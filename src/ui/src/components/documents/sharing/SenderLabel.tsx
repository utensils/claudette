import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { RelayContact, RelayStatus, RelayVerifiedBy } from "../../../types/relay";
import type { RelayReceivedDocument } from "../../../types/relayDocuments";
import { FingerprintCompare } from "../../people/FingerprintCompare";
import { KeyChangeWarning } from "../../people/KeyChangeWarning";
import { verifiedByHintKey, verifiedByKey } from "../../people/peopleModel";
import styles from "./Sharing.module.css";

/** How far the sender of a received document is confirmed. */
export type SenderTrust =
  | { kind: "own" }
  | { kind: "identity_changed"; contact: RelayContact | undefined }
  | { kind: "verified"; by: Exclude<RelayVerifiedBy, "first_use"> }
  | { kind: "unverified"; contact: RelayContact | undefined };

/**
 * The sender's trust: this device's live pin first (a comparison made since
 * the document arrived counts), then the level recorded when it arrived.
 * A sender trusted on first use, or with nothing recorded, is unverified:
 * their name is whatever the relay's team list says.
 */
export function senderTrust(doc: RelayReceivedDocument, status: RelayStatus | null): SenderTrust {
  if (doc.from_own_account) return { kind: "own" };
  const contact = status?.teams.contacts.find((c) => c.account_id === doc.sender_account_id);
  if (contact?.status.state === "identity_changed") return { kind: "identity_changed", contact };
  const by = contact?.verified_by ?? doc.sender_trust ?? null;
  if (by === "link" || by === "compared") return { kind: "verified", by };
  return { kind: "unverified", contact };
}

/** The sender line: a name the sender chose, marked unverified unless its
 *  fingerprint was confirmed by a link or a comparison. */
export function SenderLabel({ doc }: { doc: RelayReceivedDocument }) {
  const { t } = useTranslation("documents");
  const { t: tSidebar } = useTranslation("sidebar");
  const status = useAppStore((s) => s.relayStatus);
  const trust = senderTrust(doc, status);
  const name = doc.sender_name ?? t("share.unknown_person");
  if (trust.kind === "own") {
    return <span className={styles.badge}>{t("received.from_own")}</span>;
  }
  if (trust.kind === "verified") {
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
  }
  return (
    <>
      <span className={styles.badge} title={t("received.unverified_hint")} data-testid="received-unverified">
        {t("received.from_unverified", { name })}
      </span>
      {trust.kind === "identity_changed" && (
        <span className={styles.badge}>{tSidebar("people_identity_changed_badge")}</span>
      )}
    </>
  );
}

/** Under an open received document: what to do about an unconfirmed
 *  sender. The comparison is People's own; a match records "compared". */
export function SenderTrustNotice({ doc }: { doc: RelayReceivedDocument }) {
  const { t } = useTranslation("documents");
  const status = useAppStore((s) => s.relayStatus);
  const trust = senderTrust(doc, status);
  if (trust.kind === "identity_changed") {
    return (
      <div className={styles.section} data-testid="received-identity-changed">
        <div className={styles.warning} role="alert">
          {t("received.identity_changed")}
        </div>
        {/* The same re-verification People offers. */}
        {trust.contact && <KeyChangeWarning contact={trust.contact} />}
      </div>
    );
  }
  if (trust.kind !== "unverified") return null;
  const comparable = trust.contact?.status.state === "pinned" && !!trust.contact.fingerprint;
  return (
    <div className={styles.note} data-testid="received-compare">
      <div className={styles.section}>
        <span>{t("received.unverified_hint")}</span>
        {comparable && (
          <>
            <span className={styles.sectionTitle}>{t("received.compare_title")}</span>
            <FingerprintCompare accountId={doc.sender_account_id} />
          </>
        )}
      </div>
    </div>
  );
}
