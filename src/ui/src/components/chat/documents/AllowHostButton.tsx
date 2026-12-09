import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "../../ui";
import { Modal } from "../../modals/Modal";
import shared from "../../modals/shared.module.css";
import { allowDocumentHost, checkAllowableHost } from "./docCardActions";
import styles from "./DocumentToolCard.module.css";

type Phase =
  | { kind: "idle" }
  | { kind: "confirm" }
  | { kind: "saving" }
  | { kind: "allowed" }
  | { kind: "error"; message: string };

/**
 * "Allow host" for one blocked-host warning: a confirmation naming the exact
 * host, then the Settings allowlist setter. The outcome shows inline.
 */
export function AllowHostButton({
  host,
  named = false,
}: {
  host: string | null;
  /** Put the host in the label: several warnings name different hosts. */
  named?: boolean;
}) {
  const { t } = useTranslation("documents");
  const { t: tCommon } = useTranslation("common");
  const [phase, setPhase] = useState<Phase>({ kind: "idle" });
  const check = checkAllowableHost(host);

  if (!check.ok) {
    // No host, or one the allowlist would refuse (D5): nothing to offer.
    return host ? <span className={styles.inlineNote}>{t("chat.allow_host_invalid")}</span> : null;
  }
  if (phase.kind === "allowed") {
    return (
      <span className={styles.inlineNote} role="status">
        {t("chat.allow_host_done")}
      </span>
    );
  }

  const confirm = async () => {
    setPhase({ kind: "saving" });
    try {
      await allowDocumentHost(check.host);
      setPhase({ kind: "allowed" });
    } catch (err) {
      setPhase({ kind: "error", message: err instanceof Error ? err.message : String(err) });
    }
  };

  return (
    <>
      <Button
        size="sm"
        onClick={() => setPhase({ kind: "confirm" })}
        disabled={phase.kind === "saving"}
        aria-label={t("chat.allow_host_aria", { host: check.host })}
      >
        {named ? t("chat.allow_named_host", { host: check.host }) : t("chat.allow_host")}
      </Button>
      {phase.kind === "error" && (
        <span className={styles.inlineError} role="alert">
          {t("chat.allow_host_failed", { error: phase.message })}
        </span>
      )}
      {phase.kind === "confirm" && (
        <Modal title={t("chat.allow_host_title")} onClose={() => setPhase({ kind: "idle" })}>
          <p className={shared.hint}>{t("chat.allow_host_body")}</p>
          <p className={styles.confirmHost} data-testid="document-allow-host-name">
            {check.host}
          </p>
          <div className={shared.actions}>
            <button
              type="button"
              className={shared.btn}
              onClick={() => setPhase({ kind: "idle" })}
              autoFocus
            >
              {tCommon("cancel")}
            </button>
            <button type="button" className={shared.btnPrimary} onClick={() => void confirm()}>
              {t("chat.allow_host_confirm")}
            </button>
          </div>
        </Modal>
      )}
    </>
  );
}
