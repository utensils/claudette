import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button, Icon } from "../../ui";
import { harnessLabel } from "../library/libraryModel";
import { DocumentRef, MetaLink, type OpenDocumentLink } from "../pane/MetaLinks";
import { clipText, isAcceptanceProposed } from "../status/statusModel";
import { metaRowModel } from "../pane/metaRowModel";
import type { DocumentRecord, DocumentVersion } from "../../../types/documents";
import { TagEditor } from "./TagEditor";
import { formatBytes, type ChatTarget, type ChatTargetReason } from "./reviewModel";
import styles from "./Review.module.css";

export interface DetailsTabProps {
  record: DocumentRecord;
  /** The version on screen (the newer side of a comparison). */
  version: DocumentVersion | undefined;
  chat: ChatTarget;
  onOpenChat: () => void;
  onTagsUpdated: () => Promise<void>;
  onOpenDocument: OpenDocumentLink;
}

/** The Details tab: where the version was made, the document's tags and
 *  metadata, what the version loads and its size. Names are the snapshots stored with the
 *  version (D9), so they read right after a workspace is deleted. */
export function DetailsTab({
  record,
  version,
  chat,
  onOpenChat,
  onTagsUpdated,
  onOpenDocument,
}: DetailsTabProps) {
  const { t } = useTranslation("documents");
  const author = version?.author;
  const restored = version?.source === "restore";
  const disabledReason = chat.kind === "unavailable" ? chatReason(t, chat.reason) : chat.kind === "checking" ? t("review.chat_checking") : null;
  const chatLabel = author?.harness
    ? t("review.session", { harness: harnessLabel(author.harness) })
    : t("review.session_plain");

  return (
    <div className={styles.details}>
      <h3 className={styles.panelLabel}>{t("review.made_in")}</h3>
      {restored && version?.restored_from != null ? (
        <p className={styles.provLine}>{t("review.restored_by_you", { n: version.restored_from })}</p>
      ) : (
        <ul className={styles.provList}>
          {author?.repository_name && (
            <li className={styles.provLine}>
              <Icon name="repository" size={14} />
              <span>{author.repository_name}</span>
            </li>
          )}
          {author?.workspace_name && (
            <li className={styles.provLine}>
              <Icon name="branch" size={14} />
              <span>{author.workspace_name}</span>
            </li>
          )}
          {author?.chat_session_id && (
            <li className={styles.provLine}>
              <Icon name="chat" size={14} />
              <span>{chatLabel}</span>
            </li>
          )}
        </ul>
      )}
      <div className={styles.chatAction}>
        <Button
          size="sm"
          disabled={chat.kind !== "ok"}
          onClick={onOpenChat}
          aria-describedby={disabledReason ? "review-chat-reason" : undefined}
        >
          {t("review.open_chat")}
        </Button>
        {disabledReason !== null && (
          <p id="review-chat-reason" className={styles.note} data-testid="review-chat-reason">
            {disabledReason}
          </p>
        )}
      </div>

      <h3 className={styles.panelLabel}>{t("review.tags")}</h3>
      <TagEditor documentId={record.id} tags={record.tags} onUpdated={onTagsUpdated} />

      <DocumentMetadata record={record} onOpenDocument={onOpenDocument} />

      <h3 className={styles.panelLabel}>{t("review.loads")}</h3>
      {version && version.hosts.length > 0 ? (
        <ul className={styles.hostList}>
          {version.hosts.map((host) => (
            <li key={host} className={styles.mono}>
              {host}
            </li>
          ))}
        </ul>
      ) : (
        <span className={styles.dim}>{t("review.loads_none")}</span>
      )}

      <h3 className={styles.panelLabel}>{t("review.size")}</h3>
      {version && (
        <span className={`${styles.mono} ${styles.dim}`}>
          {t("review.size_value", {
            size: formatBytes(version.byte_size),
            words: t("review.words", { count: version.word_count }),
          })}
        </span>
      )}
    </div>
  );
}

/** What `doc_update_meta` set, one labelled line each. Untrusted, like the
 *  pane's metadata row: clipped text, never markup. */
function DocumentMetadata({
  record,
  onOpenDocument,
}: {
  record: DocumentRecord;
  onOpenDocument: OpenDocumentLink;
}) {
  const { t } = useTranslation("documents");
  const m = metaRowModel(record);
  // There is room here for every reviewer.
  const reviewers = record.reviewers.map((r) => clipText(r)).filter((r) => r !== "");
  const rows: { key: string; label: string; value: ReactNode }[] = [];
  if (m.author) rows.push({ key: "author", label: t("review.meta_author"), value: m.author });
  if (m.audience) rows.push({ key: "for", label: t("review.meta_for"), value: m.audience });
  if (reviewers.length > 0) {
    rows.push({ key: "reviewers", label: t("review.meta_reviewers"), value: reviewers.join(", ") });
  }
  if (isAcceptanceProposed(record)) {
    rows.push({
      key: "proposed",
      label: t("lifecycle.filter_status"),
      value: t("lifecycle.acceptance_requested"),
    });
  }
  if (record.status === "accepted" && record.accepted_version !== null) {
    rows.push({
      key: "accepted",
      label: t("lifecycle.filter_status"),
      value: t("lifecycle.accepted_at_version", { version: record.accepted_version }),
    });
  }
  if (record.supersedes) {
    rows.push({
      key: "supersedes",
      label: t("lifecycle.replaces"),
      value: <DocumentRef id={record.supersedes} onOpen={onOpenDocument} />,
    });
  }
  if (record.superseded_by) {
    rows.push({
      key: "superseded-by",
      label: t("lifecycle.replaced_by"),
      value: <DocumentRef id={record.superseded_by} onOpen={onOpenDocument} />,
    });
  }
  if (m.links.length > 0) {
    rows.push({
      key: "links",
      label: t("review.meta_links"),
      value: (
        <ul className={styles.linkList}>
          {m.links.map((link, i) => (
            <li key={`${link.kind}:${link.target}:${i}`}>
              <MetaLink
                link={link}
                workspaceId={record.provenance.workspace_id}
                onOpenDocument={onOpenDocument}
              />
            </li>
          ))}
        </ul>
      ),
    });
  }
  return (
    <>
      {rows.map((row) => (
        <div key={row.key} className={styles.metaRow} data-meta={row.key}>
          <h3 className={styles.panelLabel}>{row.label}</h3>
          <div className={styles.metaValue}>{row.value}</div>
        </div>
      ))}
    </>
  );
}

function chatReason(t: TFunction<"documents">, reason: ChatTargetReason): string {
  switch (reason) {
    case "restore":
      return t("review.chat_none_restore");
    case "cli":
      return t("review.chat_none_cli");
    case "workspace_gone":
      return t("review.chat_workspace_gone");
    case "workspace_archived":
      return t("review.chat_workspace_archived");
    case "session_gone":
      return t("review.chat_session_gone");
    case "session_archived":
      return t("review.chat_session_archived");
    case "check_failed":
      return t("review.chat_check_failed");
    case "session_elsewhere":
      return t("review.chat_session_elsewhere");
    case "none":
      return t("review.chat_none");
  }
}
