import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { getDocumentVersion } from "../../../services/tauri/documents";
import { LoadingLabel } from "../../ui";
import styles from "./DocumentPane.module.css";

export interface DocumentSourceViewProps {
  documentId: string;
  version: number;
}

/**
 * The stored HTML of one version, read-only, as text. The markup is passed to
 * React as a text child, so it is escaped and never parsed in the app origin.
 * Never render it any other way: the only place a document is rendered as
 * HTML is `DocumentFrame`.
 */
export function DocumentSourceView({ documentId, version }: DocumentSourceViewProps) {
  const { t } = useTranslation("documents");
  const [state, setState] = useState<
    | { status: "loading" }
    | { status: "ready"; html: string }
    | { status: "error"; message: string }
  >({ status: "loading" });

  useEffect(() => {
    let cancelled = false;
    setState({ status: "loading" });
    getDocumentVersion(documentId, version).then(
      (content) => {
        if (!cancelled) setState({ status: "ready", html: content.html });
      },
      (err: unknown) => {
        if (!cancelled) setState({ status: "error", message: String(err) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [documentId, version]);

  if (state.status === "loading") {
    return (
      <div className={styles.status}>
        <LoadingLabel />
      </div>
    );
  }
  if (state.status === "error") {
    return (
      <div className={styles.status} role="alert">
        {t("pane.source_error")}
      </div>
    );
  }
  return (
    <pre
      className={styles.source}
      data-testid="document-pane-source"
      // Focusable so the keyboard can scroll it.
      tabIndex={0}
      aria-label={t("pane.source_label", { version })}
    >
      {state.html}
    </pre>
  );
}
