import { useState } from "react";
import { useTranslation } from "react-i18next";
import { allowWorkspaceCode } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { isCodeUntrusted } from "../../utils/codeTrust";
import { Button, Icon } from "../ui";
import styles from "./UntrustedCodeBanner.module.css";

/**
 * Says why scripts and environment are off in a workspace made from a fork
 * PR, and lets the user allow the code. Shown under every view of the
 * workspace (chat, files, diff, terminal), since the gate affects them all.
 */
export function UntrustedCodeBanner({ workspaceId }: { workspaceId: string }) {
  const { t } = useTranslation("chat");
  const workspace = useAppStore((s) => s.workspaces.find((w) => w.id === workspaceId));
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!workspace || !isCodeUntrusted(workspace)) return null;

  const allow = async () => {
    setBusy(true);
    setError(null);
    try {
      await allowWorkspaceCode(workspaceId);
      const store = useAppStore.getState();
      store.updateWorkspace(workspaceId, { code_trust: "trusted" });
      // A paired server resolves its own workspaces' environment.
      if (!workspace.remote_connection_id) store.retryWorkspaceEnvironment(workspaceId);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className={styles.banner} aria-label={t("untrusted_code_label")}>
      <Icon name="warning" className={styles.icon} />
      <div className={styles.text}>
        <span>{t("untrusted_code_message")}</span>
        {error && (
          <span className={styles.error} role="alert">
            {t("untrusted_code_allow_failed", { error })}
          </span>
        )}
      </div>
      <Button size="sm" onClick={() => void allow()} disabled={busy}>
        {t("untrusted_code_allow")}
      </Button>
    </section>
  );
}
