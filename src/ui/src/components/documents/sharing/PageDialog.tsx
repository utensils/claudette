import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import {
  relayCreatePage,
  relayListPages,
  relayRemovePage,
  relayUpdatePage,
} from "../../../services/tauri/relayDocuments";
import { useAppStore } from "../../../stores/useAppStore";
import type {
  RelayOutgoingPage,
  RelayPageMode,
  RelayPagesList,
} from "../../../types/relayDocuments";
import { Modal } from "../../modals/Modal";
import { Button, LoadingLabel, SegmentedControl } from "../../ui";
import { ExpiryPicker } from "./ExpiryPicker";
import { PageRow } from "./PageRow";
import {
  defaultExpiry,
  errorCode,
  expiryChoices,
  pageErrorKey,
  type PageErrorKey,
  pagesOffered,
  pagesOfDocument,
} from "./shareModel";
import styles from "./Sharing.module.css";

/** A page address shown once. Held only in this dialog's state (D83). */
interface Shown {
  mode: RelayPageMode;
  link: string;
  /** The old page a new private link replaces, which is still live. */
  replaces: string | null;
}

/**
 * A public page or a private link of the version on screen (D83). A public
 * page needs the person's explicit confirmation that the relay operator can
 * read it, asked again on every update. A private link's address holds its
 * key: it is shown once, in this dialog's state only, never logged, and
 * closing before copying it asks first.
 *
 * Page operations queue behind any upload in flight, so the list can wait
 * minutes: the form never waits for it, and the list shows as loading or
 * waiting instead.
 */
export function PageDialog({
  documentId,
  version,
  onClose,
}: {
  documentId: string;
  /** The version on screen. */
  version: number;
  onClose: () => void;
}) {
  const { t } = useTranslation("documents");
  const status = useAppStore((s) => s.relayStatus);
  const offered = pagesOffered(status);
  const choices = expiryChoices(status?.relay?.limits?.page_max_expiry_seconds);
  const expiryMax =
    status?.relay?.limits?.page_max_expiry_seconds ?? choices[choices.length - 1];
  const [mode, setMode] = useState<RelayPageMode>("private_link");
  const [confirmed, setConfirmed] = useState(false);
  const [expiry, setExpiry] = useState(() => defaultExpiry(choices));
  const [uploading, setUploading] = useState(false);
  const [shown, setShown] = useState<Shown | null>(null);
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const [closeWarning, setCloseWarning] = useState<"uncopied" | "uploading" | null>(null);
  const [error, setError] = useState<PageErrorKey | null>(null);
  const [list, setList] = useState<RelayPagesList | null>(null);
  const [listFailed, setListFailed] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const mounted = useRef(true);
  const uploadingMode = useRef<RelayPageMode | null>(null);
  const listSeq = useRef(0);

  // Set in the body too: StrictMode runs the cleanup once in development.
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const loadList = useCallback(() => {
    const seq = ++listSeq.current;
    setListFailed(false);
    relayListPages().then(
      (l) => {
        if (mounted.current && seq === listSeq.current) setList(l);
      },
      () => {
        if (mounted.current && seq === listSeq.current) setListFailed(true);
      },
    );
  }, []);

  useEffect(() => {
    if (offered) loadList();
  }, [offered, loadList]);

  const requestClose = () => {
    if (uploading && uploadingMode.current === "private_link") setCloseWarning("uploading");
    else if (shown?.mode === "private_link" && !copied) setCloseWarning("uncopied");
    else onClose();
  };

  /** Run a page operation that uploads; the list waits until it is done. */
  const upload = async (run: () => Promise<Shown | null>, uploadMode: RelayPageMode) => {
    if (uploading) return;
    uploadingMode.current = uploadMode;
    setUploading(true);
    setError(null);
    setMessage(null);
    try {
      const next = await run();
      if (!mounted.current) return;
      if (next) {
        setShown(next);
        setCopied(false);
        setCopyFailed(false);
      }
    } catch (e) {
      if (!mounted.current) return;
      setError(pageErrorKey(errorCode(e)));
    } finally {
      uploadingMode.current = null;
      if (mounted.current) {
        setUploading(false);
        setConfirmed(false);
        loadList();
      }
    }
  };

  const create = () =>
    void upload(async () => {
      const r = await relayCreatePage(
        documentId,
        version,
        mode,
        mode === "public" && confirmed,
        expiry,
      );
      return { mode: r.page.mode, link: r.link, replaces: null };
    }, mode);

  const update = (
    page: RelayOutgoingPage,
    pasted: string | null,
    publicConfirmed: boolean,
    expiresInSeconds: number,
  ) =>
    void upload(async () => {
      const r = await relayUpdatePage(
        page.id,
        version,
        pasted,
        page.mode === "public" && publicConfirmed,
        expiresInSeconds,
      );
      if (r.link === null) {
        setMessage(t("pages.updated"));
        return null;
      }
      return { mode: r.page.mode, link: r.link, replaces: r.replaces };
    }, page.mode);

  const remove = async (id: string) => {
    setError(null);
    setMessage(null);
    try {
      await relayRemovePage(id);
      if (!mounted.current) return;
      setMessage(t("pages.removed"));
      setShown((s) => (s && s.replaces === id ? { ...s, replaces: null } : s));
    } catch (e) {
      if (mounted.current) setError(pageErrorKey(errorCode(e)));
    } finally {
      if (mounted.current && !uploading) loadList();
    }
  };

  const copy = async (text: string) => {
    try {
      await writeText(text);
      setCopied(true);
      setCopyFailed(false);
    } catch {
      setCopyFailed(true);
    }
  };

  /** A listed public page's address: its own confirmation, never the
   *  shown link's (which would let an uncopied private link close silently). */
  const copyAddress = async (url: string): Promise<boolean> => {
    try {
      await writeText(url);
      return true;
    } catch {
      return false;
    }
  };

  // A private link not yet copied must not be replaced by another upload.
  const linkUncopied = shown?.mode === "private_link" && !copied;

  const pages = list ? pagesOfDocument(list.pages, documentId) : [];
  const canCreate = offered && !uploading && (mode === "private_link" || confirmed);

  return (
    <Modal title={t("pages.title")} onClose={requestClose} wide>
      <div className={styles.stack} data-testid="page-dialog">
        {!offered && <span className={styles.hint}>{t("pages.unavailable")}</span>}

        {offered && shown && (
          <div className={styles.section} data-testid="page-link-shown">
            <span className={styles.sectionTitle}>
              {shown.mode === "public" ? t("pages.link_public_title") : t("pages.link_private_title")}
            </span>
            {shown.mode === "private_link" && (
              <span className={styles.hint}>{t("pages.link_once")}</span>
            )}
            <input
              className={styles.input}
              value={shown.link}
              readOnly
              aria-label={t("pages.link_label")}
              onFocus={(e) => e.currentTarget.select()}
              data-testid="page-link"
            />
            <span className={styles.hint}>{t("pages.secret_note")}</span>
            <div className={styles.actions}>
              {copied && <span className={styles.hint}>{t("pages.copied")}</span>}
              {copyFailed && <span className={styles.error}>{t("pages.copy_failed")}</span>}
              <Button variant="secondary" onClick={() => void copy(shown.link)}>
                {t("pages.copy")}
              </Button>
            </div>
            {shown.replaces && (
              <div className={styles.warning} data-testid="page-replaces">
                <span>{t("pages.replaces_offer")}</span>
                <div className={styles.actions}>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => setShown({ ...shown, replaces: null })}
                  >
                    {t("pages.keep_old")}
                  </Button>
                  <Button
                    size="sm"
                    variant="destructive"
                    onClick={() => shown.replaces && void remove(shown.replaces)}
                  >
                    {t("pages.remove_old")}
                  </Button>
                </div>
              </div>
            )}
          </div>
        )}

        {offered && !shown && (
          <>
            <span className={styles.hint}>{t("pages.version_note", { version })}</span>
            <div className={styles.section}>
              <span className={styles.sectionTitle}>{t("pages.mode_label")}</span>
              <SegmentedControl<RelayPageMode>
                aria-label={t("pages.mode_label")}
                size="sm"
                value={mode}
                onChange={(m) => {
                  setMode(m);
                  setConfirmed(false);
                }}
                options={[
                  { value: "private_link", label: t("pages.mode_private"), disabled: uploading },
                  { value: "public", label: t("pages.mode_public"), disabled: uploading },
                ]}
              />
              <div className={styles.note} data-testid="page-mode-body">
                {mode === "public" ? t("pages.public_body") : t("pages.private_body")}
              </div>
              {mode === "public" && (
                <label className={styles.check}>
                  <input
                    type="checkbox"
                    checked={confirmed}
                    disabled={uploading}
                    onChange={(e) => setConfirmed(e.target.checked)}
                    data-testid="page-public-confirm"
                  />
                  <span>{t("pages.public_confirm")}</span>
                </label>
              )}
              <span className={styles.hint}>{t("pages.secret_note")}</span>
            </div>
            <ExpiryPicker
              label={t("pages.expiry_label")}
              hint={t("pages.expiry_hint")}
              choices={choices}
              value={expiry}
              onChange={setExpiry}
              disabled={uploading}
            />
          </>
        )}

        {error && (
          <div className={styles.error} role="alert">
            {t(error)}
          </div>
        )}
        {message && (
          <span className={styles.hint} role="status">
            {message}
          </span>
        )}

        {closeWarning && (
          <div className={styles.warning} role="alert" data-testid="page-close-warning">
            <span>
              {closeWarning === "uploading" ? t("pages.close_uploading") : t("pages.close_uncopied")}
            </span>
            <div className={styles.actions}>
              <Button size="sm" variant="ghost" onClick={() => setCloseWarning(null)}>
                {t("pages.keep_open")}
              </Button>
              <Button size="sm" variant="secondary" onClick={onClose}>
                {t("pages.close_anyway")}
              </Button>
            </div>
          </div>
        )}

        <div className={styles.actions}>
          {shown ? (
            <Button variant="secondary" onClick={requestClose}>
              {t("pages.done")}
            </Button>
          ) : (
            <>
              <Button variant="ghost" onClick={requestClose}>
                {t("pages.cancel")}
              </Button>
              {offered && (
                <Button
                  variant="primary"
                  disabled={!canCreate}
                  onClick={create}
                  data-testid="page-create"
                >
                  {uploading
                    ? t("pages.uploading")
                    : mode === "public"
                      ? t("pages.create_public")
                      : t("pages.create_private")}
                </Button>
              )}
            </>
          )}
        </div>

        {offered && (
          <div className={styles.section} data-testid="page-list">
            <span className={styles.sectionTitle}>{t("pages.list_title")}</span>
            {uploading && list !== null && (
              <span className={styles.hint}>{t("pages.list_waiting")}</span>
            )}
            {list === null && !listFailed && <LoadingLabel />}
            {listFailed && (
              <div className={styles.actions}>
                <span className={styles.error}>{t("pages.list_failed")}</span>
                <Button size="sm" variant="ghost" disabled={uploading} onClick={loadList}>
                  {t("pages.list_retry")}
                </Button>
              </div>
            )}
            {list !== null && !list.synced && (
              <span className={styles.hint}>{t("pages.list_unsynced")}</span>
            )}
            {list !== null && pages.length === 0 && (
              <span className={styles.hint}>{t("pages.list_empty")}</span>
            )}
            {pages.length > 0 && (
              <ul className={styles.list}>
                {pages.map((p) => (
                  <PageRow
                    key={p.id}
                    page={p}
                    version={version}
                    expiryChoices={choices}
                    expiryMax={expiryMax}
                    busy={uploading || linkUncopied}
                    onCopy={copyAddress}
                    onUpdate={update}
                    onRemove={(id) => void remove(id)}
                  />
                ))}
              </ul>
            )}
          </div>
        )}
      </div>
    </Modal>
  );
}
