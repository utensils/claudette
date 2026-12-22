import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { RelayOutgoingPage } from "../../../types/relayDocuments";
import { Button } from "../../ui";
import { ExpiryPicker } from "./ExpiryPicker";
import { canUpdatePage, defaultExpiry, expiryLabel, keepExpirySeconds } from "./shareModel";
import styles from "./Sharing.module.css";

const STATE_KEYS = {
  live: "pages.state_live",
  taken_down: "pages.state_taken_down",
  pending: "pages.state_pending",
} as const;

/**
 * One page of the document: its kind, version, state and expiry, with
 * Copy address (a public page), Update (to the version on screen) and
 * Remove. Updating a public page asks again that the relay operator can
 * read it; updating a private link takes the current link, pasted back, to
 * keep its address. A pasted link stays in this row's state only.
 */
export function PageRow({
  page,
  version,
  expiryChoices,
  expiryMax,
  busy,
  onCopy,
  onUpdate,
  onRemove,
}: {
  page: RelayOutgoingPage;
  version: number;
  /** The expiry choices (seconds) the relay allows. */
  expiryChoices: number[];
  /** The longest expiry (seconds) the relay allows. */
  expiryMax: number;
  busy: boolean;
  /** Copies a public page's address; resolves to whether it worked. */
  onCopy: (url: string) => Promise<boolean>;
  onUpdate: (
    page: RelayOutgoingPage,
    pasted: string | null,
    publicConfirmed: boolean,
    expiresInSeconds: number,
  ) => void;
  onRemove: (id: string) => void;
}) {
  const { t, i18n } = useTranslation("documents");
  const [updating, setUpdating] = useState(false);
  const [pasted, setPasted] = useState("");
  const [confirmed, setConfirmed] = useState(false);
  const [removing, setRemoving] = useState(false);
  const [copied, setCopied] = useState<boolean | null>(null);
  const [expiry, setExpiry] = useState(() => defaultExpiry(expiryChoices));
  // "Keep current expiry": the default for an update, when the page has
  // time left. The seconds are worked out when the update is sent.
  const [keep, setKeep] = useState(false);
  const [canKeep, setCanKeep] = useState(false);
  const lifetime = expiryLabel(page.expires_at, Date.now(), i18n.language);
  const updatable = canUpdatePage(page, version);

  const closeUpdate = () => {
    setUpdating(false);
    setPasted("");
    setConfirmed(false);
  };

  return (
    <li className={styles.row} data-testid="page-row" data-state={page.state}>
      <div className={styles.rowMain}>
        <span>
          {page.mode === "public"
            ? t("pages.row_public", { version: page.document_version })
            : t("pages.row_private", { version: page.document_version })}
        </span>
        <span className={page.state === "pending" ? styles.error : styles.rowMeta}>
          {t(STATE_KEYS[page.state])}
          {" · "}
          {lifetime.expired
            ? t("pages.expired", { date: lifetime.date })
            : t("pages.expires", { date: lifetime.date })}
        </span>
        {copied === false && <span className={styles.error}>{t("pages.copy_failed")}</span>}
        {updating && (
          <div className={styles.section}>
            <span className={styles.sectionTitle}>{t("pages.update_title", { version })}</span>
            {page.mode === "public" ? (
              <>
                <span className={styles.hint}>{t("pages.public_body")}</span>
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={confirmed}
                    disabled={busy}
                    onChange={(e) => setConfirmed(e.target.checked)}
                    data-testid="page-update-confirm"
                  />
                  <span>{t("pages.public_confirm")}</span>
                </label>
              </>
            ) : (
              <>
                <input
                  className={styles.input}
                  value={pasted}
                  onChange={(e) => setPasted(e.target.value)}
                  aria-label={t("pages.update_paste_label")}
                  placeholder={t("pages.update_paste_label")}
                  autoComplete="off"
                  spellCheck={false}
                />
                <span className={styles.hint}>{t("pages.update_paste_hint")}</span>
              </>
            )}
            <ExpiryPicker
              label={t("pages.expiry_label")}
              hint={t("pages.update_expiry_hint")}
              choices={expiryChoices}
              value={expiry}
              onChange={(seconds) => {
                setKeep(false);
                setExpiry(seconds);
              }}
              keep={
                canKeep
                  ? { label: t("pages.expiry_keep"), selected: keep, onSelect: () => setKeep(true) }
                  : undefined
              }
              disabled={busy}
            />
            <div className={styles.actions}>
              <Button size="sm" variant="ghost" onClick={closeUpdate}>
                {t("pages.cancel")}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                disabled={busy || (page.mode === "public" && !confirmed)}
                onClick={() => {
                  const link = pasted.trim();
                  const kept = keep
                    ? keepExpirySeconds(page.expires_at, Date.now(), expiryMax)
                    : null;
                  onUpdate(page, link === "" ? null : link, confirmed, kept ?? expiry);
                  closeUpdate();
                }}
                data-testid="page-update-submit"
              >
                {t("pages.update_submit")}
              </Button>
            </div>
          </div>
        )}
        {removing && (
          <div className={styles.warning} role="alert">
            <span>{t("pages.remove_confirm")}</span>
            <div className={styles.actions}>
              <Button size="sm" variant="ghost" onClick={() => setRemoving(false)}>
                {t("pages.cancel")}
              </Button>
              <Button
                size="sm"
                variant="destructive"
                disabled={busy}
                onClick={() => {
                  setRemoving(false);
                  onRemove(page.id);
                }}
                data-testid="page-remove-confirm"
              >
                {t("pages.remove")}
              </Button>
            </div>
          </div>
        )}
      </div>
      {!updating && !removing && (
        <>
          {page.mode === "public" && page.url && page.state === "live" && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                if (page.url) void onCopy(page.url).then(setCopied);
              }}
            >
              {copied === true ? t("pages.copied") : t("pages.copy_address")}
            </Button>
          )}
          {updatable && (
            <Button
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => {
                // Default to keeping the expiry where it is, so an update
                // never shortens or extends a page by surprise.
                const left = keepExpirySeconds(page.expires_at, Date.now(), expiryMax) !== null;
                setCanKeep(left);
                setKeep(left);
                setExpiry(defaultExpiry(expiryChoices));
                setUpdating(true);
              }}
            >
              {t("pages.update", { version })}
            </Button>
          )}
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => setRemoving(true)}>
            {t("pages.remove")}
          </Button>
        </>
      )}
    </li>
  );
}
