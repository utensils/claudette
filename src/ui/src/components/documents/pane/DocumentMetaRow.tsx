import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { DocumentRecord } from "../../../types/documents";
import { isAcceptanceProposed } from "../status/statusModel";
import { DocumentRef, MetaLink } from "./MetaLinks";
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
