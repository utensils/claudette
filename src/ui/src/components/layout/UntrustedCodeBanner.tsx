import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { allowWorkspaceCode, workspaceCodeHead } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { isCodeUntrusted, markCodeAllowed } from "../../utils/codeTrust";
import { Button, Icon } from "../ui";
import styles from "./UntrustedCodeBanner.module.css";

/**
 * Says why scripts and environment are off in a workspace made from a fork
 * PR, and lets the user allow the code. Shown under every view of the
 * workspace (chat, files, diff, terminal), since the gate affects them all.
 *
 * It names the commit, and the answer covers only that one: the backend
 * refuses when the workspace has moved on since.
 */
export function UntrustedCodeBanner({ workspaceId }: { workspaceId: string }) {
  const { t } = useTranslation("chat");
  const untrusted = useAppStore((s) =>
    s.workspaces.some((w) => w.id === workspaceId && isCodeUntrusted(w)),
  );
  const [head, setHead] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const loadHead = useCallback(
    () => workspaceCodeHead(workspaceId).then(setHead),
    [workspaceId],
  );
  useEffect(() => {
    if (untrusted) loadHead().catch((e) => setError(String(e)));
  }, [untrusted, loadHead]);

  if (!untrusted) return null;

  const allow = async () => {
    if (!head) return;
    setBusy(true);
    setError(null);
    try {
      await allowWorkspaceCode(workspaceId, head);
      markCodeAllowed(workspaceId);
    } catch (e) {
      setError(String(e));
      // It may have failed because of a new commit: show that one.
      await loadHead().catch(() => setHead(null));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className={styles.banner} aria-label={t("untrusted_code_label")}>
      <Icon name="warning" className={styles.icon} />
      <div className={styles.text}>
        <span>{t("untrusted_code_message")}</span>
        {head && (
          <span className={styles.commit}>
            {t("untrusted_code_commit", { commit: head.slice(0, 7) })}
          </span>
        )}
        {error && (
          <span className={styles.error} role="alert">
            {t("untrusted_code_allow_failed", { error })}
          </span>
        )}
      </div>
      <Button size="sm" onClick={() => void allow()} disabled={busy || !head}>
        {t("untrusted_code_allow")}
      </Button>
    </section>
  );
}
