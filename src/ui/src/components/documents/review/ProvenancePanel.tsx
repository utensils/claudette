import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button, Icon } from "../../ui";
import { harnessLabel } from "../library/libraryModel";
import { SharingButtons } from "../sharing/SharingButtons";
import type { DocumentRecord, DocumentVersion } from "../../../types/documents";
import { TagEditor } from "./TagEditor";
import { formatBytes, type ChatTarget, type ChatTargetReason } from "./reviewModel";
import styles from "./Review.module.css";

export interface ProvenancePanelProps {
  record: DocumentRecord;
  /** The version on screen (the newer side of a comparison). */
  version: DocumentVersion | undefined;
  chat: ChatTarget;
  onOpenChat: () => void;
  onTagsUpdated: () => Promise<void>;
  /** The version Restore would copy, or `null` for the current version. */
  restoreFrom: number | null;
  /** The number the restored copy would get. */
  restoreAs: number;
  restoring: boolean;
  onRestore: () => void;
  onExport: () => void;
  onOpenInBrowser: () => void;
  onToggleArchived: () => void;
  actionError: string | null;
}

/** The right column: where the version was made, its tags, what it loads,
 *  its size, and the actions. Names are the snapshots stored with the
 *  version (D9), so they read right after a workspace is deleted. */
export function ProvenancePanel({
  record,
  version,
  chat,
  onOpenChat,
  onTagsUpdated,
  restoreFrom,
  restoreAs,
  restoring,
  onRestore,
  onExport,
  onOpenInBrowser,
  onToggleArchived,
  actionError,
}: ProvenancePanelProps) {
  const { t } = useTranslation("documents");
  const author = version?.author;
  const restored = version?.source === "restore";
  const disabledReason = chat.kind === "unavailable" ? chatReason(t, chat.reason) : chat.kind === "checking" ? t("review.chat_checking") : null;
  const chatLabel = author?.harness
    ? t("review.session", { harness: harnessLabel(author.harness) })
    : t("review.session_plain");

  return (
    <aside className={styles.panel} aria-label={t("review.made_in")}>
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
      <div>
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

      <div className={styles.actions}>
        <Button
          size="sm"
          disabled={restoreFrom === null || restoring}
          title={restoreFrom === null && version ? t("review.restore_is_current", { n: version.number }) : undefined}
          onClick={onRestore}
        >
          {restoreFrom === null
            ? t("review.restore", { from: version?.number ?? "", to: restoreAs })
            : t("review.restore", { from: restoreFrom, to: restoreAs })}
        </Button>
        {restoreFrom === null && version && (
          <p className={styles.note}>{t("review.restore_is_current", { n: version.number })}</p>
        )}
        <Button size="sm" onClick={onExport}>
          {t("review.export")}
        </Button>
        <Button size="sm" onClick={onOpenInBrowser}>
          {t("review.open_in_browser")}
        </Button>
        <Button size="sm" onClick={onToggleArchived}>
          {record.archived ? t("review.unarchive") : t("review.archive")}
        </Button>
        {version && <SharingButtons documentId={record.id} version={version.number} />}
        {actionError !== null && (
          <p className={styles.error} role="alert">
            {actionError}
          </p>
        )}
      </div>
    </aside>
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
