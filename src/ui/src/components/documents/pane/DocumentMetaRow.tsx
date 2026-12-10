import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "../../../services/tauri";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentLink, DocumentRecord } from "../../../types/documents";
import { openDocumentBesideChat } from "../../chat/documents/docCardActions";
import { useDocumentRecord } from "../../chat/documents/useDocumentRecord";
import { toOpenableUrl } from "../documentFrameMessages";
import { OpenLinkConfirm } from "../OpenLinkConfirm";
import { clipText, isAcceptanceProposed } from "../status/statusModel";
import { hasMeta, metaRowModel } from "./metaRowModel";
import styles from "./DocumentMeta.module.css";

/** "Written by … · for … · reviewed by … · links …", plus the supersede
 *  links and the accepted note. Everything comes from `doc_update_meta` and
 *  is untrusted: drawn as clipped text, never markup. */
export function DocumentMetaRow({ record }: { record: DocumentRecord }) {
  const { t } = useTranslation("documents");
  const proposed = isAcceptanceProposed(record);
  if (!hasMeta(record) && !proposed) return null;
  const m = metaRowModel(record);
  const parts: ReactNode[] = [];
  if (proposed) {
    parts.push(
      <span key="proposed" data-testid="document-proposed">
        {t("lifecycle.acceptance_requested")}
      </span>,
    );
  }
  if (m.author) parts.push(<span key="author">{t("lifecycle.written_by", { name: m.author })}</span>);
  if (m.audience) parts.push(<span key="for">{t("lifecycle.for", { name: m.audience })}</span>);
  if (m.reviewers.length > 0) {
    const names = m.reviewers.join(", ");
    parts.push(
      <span key="reviewers">
        {m.moreReviewers > 0
          ? t("lifecycle.reviewed_by_more", { names, count: m.moreReviewers })
          : t("lifecycle.reviewed_by", { names })}
      </span>,
    );
  }
  if (record.supersedes) {
    parts.push(
      <span key="supersedes" data-testid="document-supersedes">
        {t("lifecycle.replaces")} <DocumentRef id={record.supersedes} />
      </span>,
    );
  }
  if (record.superseded_by) {
    parts.push(
      <span key="superseded-by" data-testid="document-superseded-by">
        {t("lifecycle.replaced_by")} <DocumentRef id={record.superseded_by} />
      </span>,
    );
  }
  if (record.status === "accepted" && record.accepted_version !== null) {
    parts.push(
      <span key="accepted">{t("lifecycle.accepted_at_version", { version: record.accepted_version })}</span>,
    );
  }
  if (m.links.length > 0) {
    parts.push(
      <span key="links" className={styles.links}>
        {t("lifecycle.links")}{" "}
        {m.links.map((link, i) => (
          <span key={`${link.kind}:${link.target}:${i}`}>
            {i > 0 && ", "}
            <MetaLink link={link} workspaceId={record.provenance.workspace_id} />
          </span>
        ))}
      </span>,
    );
  }
  return (
    <div className={styles.row} data-testid="document-meta-row">
      {parts.map((part, i) => (
        <span key={i} className={styles.part}>
          {i > 0 && <span className={styles.sep} aria-hidden="true"> · </span>}
          {part}
        </span>
      ))}
    </div>
  );
}

/** Another document, by its title (never its id). Unavailable when it was
 *  deleted or cannot be read: plain text, nothing to open. */
function DocumentRef({ id, label }: { id: string; label?: string }) {
  const { t } = useTranslation("documents");
  const lookup = useDocumentRecord(id);
  if (lookup.state === "missing") {
    return <span className={styles.inert}>{label ? clipText(label) : t("lifecycle.document_unavailable")}</span>;
  }
  const title =
    lookup.state === "found" ? clipText(lookup.record.title) : label ? clipText(label) : "…";
  return (
    <button type="button" className={styles.link} onClick={() => openDocumentBesideChat(id, null)}>
      {title}
    </button>
  );
}

function MetaLink({ link, workspaceId }: { link: DocumentLink; workspaceId: string | null }) {
  switch (link.kind) {
    case "document":
      return <DocumentRef id={link.target} label={link.label} />;
    case "workspace":
      return <WorkspaceLink link={link} workspaceId={workspaceId} />;
    default:
      return <UrlLink link={link} />;
  }
}

/** A file in the workspace the document was written in. Opens only while
 *  that workspace still exists. */
function WorkspaceLink({ link, workspaceId }: { link: DocumentLink; workspaceId: string | null }) {
  const exists = useAppStore((s) => workspaceId !== null && s.workspaces.some((w) => w.id === workspaceId && w.status === "Active"));
  const text = clipText(link.label || link.target);
  if (!exists || workspaceId === null) return <span className={styles.inert}>{text}</span>;
  return (
    <button
      type="button"
      className={styles.link}
      onClick={() => {
        const state = useAppStore.getState();
        state.selectWorkspace(workspaceId);
        state.openFileTab(workspaceId, link.target);
      }}
    >
      {text}
    </button>
  );
}

/** A web page: always behind the same confirmation the document frame uses,
 *  which shows the full address. Anything `toOpenableUrl` refuses is text. */
function UrlLink({ link }: { link: DocumentLink }) {
  const [pending, setPending] = useState<string | null>(null);
  const url = toOpenableUrl(link.target);
  const text = clipText(link.label || link.target);
  if (url === null) return <span className={styles.inert}>{text}</span>;
  return (
    <>
      <button type="button" className={styles.link} onClick={() => setPending(url)}>
        {text}
      </button>
      {pending !== null && (
        <OpenLinkConfirm
          url={pending}
          onCancel={() => setPending(null)}
          onOpen={() => {
            setPending(null);
            void openUrl(pending).catch((err) => console.warn("openUrl failed:", err));
          }}
        />
      )}
    </>
  );
}
