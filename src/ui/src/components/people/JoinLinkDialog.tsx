import { useState } from "react";
import { useTranslation } from "react-i18next";
import { relayInspectLink, relayRedeemLink } from "../../services/tauri";
import type { RelayJoinedTeam, RelayLinkPreview } from "../../types/relay";
import { Modal } from "../modals/Modal";
import { Button } from "../ui";
import { relayErrorText, toRelayUiError } from "../relay/relayModel";
import { bindingConflict } from "./peopleModel";
import { ForgetBindingForm } from "./ForgetBindingForm";
import styles from "./People.module.css";

/**
 * Join a team with an invite link someone sent. The link holds a secret:
 * it lives in this dialog's own state only (never the store, a toast or
 * the console) and is dropped when the dialog closes. Before joining, the
 * dialog shows the inviter's fingerprint from the link; when an earlier
 * link bound another fingerprint to that person, it shows both and offers
 * to forget the binding on this device (issue 1256).
 */
export function JoinLinkDialog({ onClose }: { onClose: () => void }) {
  const { t } = useTranslation("sidebar");
  const { t: tSettings } = useTranslation("settings");
  const [link, setLink] = useState("");
  const [preview, setPreview] = useState<RelayLinkPreview | null>(null);
  const [joined, setJoined] = useState<RelayJoinedTeam | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // A forget that left the conflict in place (issue 1268): the typed
  // fingerprint was the one this device already trusts for them.
  const [stillBound, setStillBound] = useState(false);

  const close = () => {
    setLink("");
    setPreview(null);
    onClose();
  };

  const run = async (f: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await f();
    } catch (e) {
      setError(relayErrorText(tSettings, toRelayUiError(e)));
    } finally {
      setBusy(false);
    }
  };

  const inspect = () => run(async () => setPreview(await relayInspectLink(link.trim())));

  const join = () =>
    run(async () => {
      try {
        const result = await relayRedeemLink(link.trim());
        setLink("");
        setJoined(result);
      } catch (e) {
        // Point a refused binding at "forget this binding".
        if (toRelayUiError(e).code === "fingerprint_bound") {
          setPreview(await relayInspectLink(link.trim()));
        }
        throw e;
      }
    });

  const reinspect = () =>
    run(async () => {
      const next = await relayInspectLink(link.trim());
      setPreview(next);
      setStillBound(bindingConflict(next));
    });

  if (joined) {
    return (
      <Modal title={t("people_join_title")} onClose={close}>
        <div className={styles.stack} data-testid="people-join-done">
          <div className={styles.hint}>
            {t("people_joined", { team: joined.name, name: joined.inviter_display_name })}
          </div>
          <div className={styles.inline}>
            <span className={styles.hint}>{t("people_fingerprint")}</span>
            <span className={styles.fingerprintLarge}>{joined.inviter_fingerprint}</span>
          </div>
          <div className={styles.hint}>
            {joined.inviter_verified ? t("people_joined_verified") : t("people_joined_compare")}
          </div>
          <div className={styles.actions}>
            <Button variant="secondary" onClick={close}>
              {t("people_done")}
            </Button>
          </div>
        </div>
      </Modal>
    );
  }

  const conflict = preview ? bindingConflict(preview) : false;
  return (
    <Modal title={t("people_join_title")} onClose={close}>
      <div className={styles.stack}>
        <label className={styles.fieldLabel} htmlFor="people-join-link">
          {t("people_join_label")}
        </label>
        <input
          id="people-join-link"
          className={styles.input}
          value={link}
          onChange={(e) => {
            setLink(e.target.value);
            setPreview(null);
            setStillBound(false);
          }}
          autoComplete="off"
          spellCheck={false}
          autoFocus
        />
        <div className={styles.hint}>{t("people_join_hint")}</div>
        {preview && (
          <div className={styles.stack} data-testid="people-link-preview">
            {!preview.for_this_relay && (
              <div className={styles.error}>{t("people_join_other_relay")}</div>
            )}
            <div className={styles.compare}>
              <span className={styles.hint}>{t("people_join_link_fp")}</span>
              <span className={styles.fingerprintLarge}>{preview.link_fingerprint}</span>
              {conflict && (
                <>
                  <span className={styles.hint}>{t("people_join_bound_fp")}</span>
                  <span className={styles.fingerprintLarge} data-testid="people-bound-fingerprint">
                    {preview.bound_fingerprint}
                  </span>
                </>
              )}
            </div>
            {conflict ? (
              <div className={styles.warning} role="alert">
                <div className={styles.hint}>{t("people_join_conflict")}</div>
                <ForgetBindingForm
                  accountId={preview.inviter_account_id}
                  onForgotten={() => void reinspect()}
                />
                {stillBound && (
                  <div className={styles.hint} data-testid="people-forget-still-bound">
                    {t("people_forget_still_bound")}
                  </div>
                )}
              </div>
            ) : (
              <div className={styles.hint}>{t("people_join_compare")}</div>
            )}
          </div>
        )}
        {error && <div className={styles.error}>{error}</div>}
        <div className={styles.actions}>
          <Button variant="ghost" onClick={close}>
            {t("people_cancel")}
          </Button>
          {preview ? (
            <Button
              variant="primary"
              disabled={busy || conflict || !preview.for_this_relay}
              onClick={() => void join()}
            >
              {t("people_join")}
            </Button>
          ) : (
            <Button variant="primary" disabled={busy || !link.trim()} onClick={() => void inspect()}>
              {t("people_join_check")}
            </Button>
          )}
        </div>
      </div>
    </Modal>
  );
}
