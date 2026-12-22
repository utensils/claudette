import { useEffect, useRef, useState, type KeyboardEvent, type Ref } from "react";
import { useTranslation } from "react-i18next";
import { Icon, MenuItem, MenuSurface } from "../../ui";
import { formatTimeAgo } from "../../project/timeAgo";
import type { DocumentSearchHit } from "../../../types/documents";
import { StatusChip } from "../status/StatusChip";
import { DocumentThumbnail } from "../DocumentThumbnail";
import { SnippetText } from "./SnippetText";
import { harnessLabel, provenanceLabel } from "./libraryModel";
import styles from "./DocumentCard.module.css";

export type LibraryView = "grid" | "list";

export interface DocumentCardProps {
  hit: DocumentSearchHit;
  view: LibraryView;
  /** The one item in the roving tab order. */
  active: boolean;
  openRef: Ref<HTMLButtonElement>;
  onOpen: (documentId: string) => void;
  onFocusItem: () => void;
  onKeyDown: (e: KeyboardEvent<HTMLButtonElement>) => void;
  onTogglePinned: (documentId: string, pinned: boolean) => void;
  onToggleArchived: (documentId: string, archived: boolean) => void;
  onOpenInBrowser: (documentId: string) => void;
}

/** One document in the library, as a grid card or a list row. Everything
 *  read from the document (title, description, names, snippet) goes in as
 *  text. The open control covers the whole card; pin and the menu sit above
 *  it as siblings, never nested inside it. */
export function DocumentCard({
  hit,
  view,
  active,
  openRef,
  onOpen,
  onFocusItem,
  onKeyDown,
  onTogglePinned,
  onToggleArchived,
  onOpenInBrowser,
}: DocumentCardProps) {
  const { t } = useTranslation("documents");
  const doc = hit.document;
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (e.target instanceof Node && !menuRootRef.current?.contains(e.target)) setMenuOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [menuOpen]);

  // The newest version's names, the same ones the filter choices use.
  const where = provenanceLabel(hit.current);
  const harness = hit.current.harness ? harnessLabel(hit.current.harness) : null;
  const snippet = hit.snippet && hit.snippet.text.trim() !== "" ? hit.snippet : null;
  const pinLabel = doc.pinned ? t("library.unpin") : t("library.pin");
  const tabIndex = active ? 0 : -1;

  const choose = (action: () => void) => () => {
    setMenuOpen(false);
    action();
  };

  return (
    <li className={styles.item} data-view={view} data-testid="document-item">
      <div className={`${styles.card} ${doc.archived ? styles.archived : ""}`}>
        <DocumentThumbnail
          documentId={doc.id}
          version={doc.current_version}
          className={styles.thumb}
        />
        <div className={styles.text}>
          <button
            ref={openRef}
            type="button"
            className={styles.open}
            tabIndex={tabIndex}
            data-doc-id={doc.id}
            onClick={() => onOpen(doc.id)}
            onFocus={onFocusItem}
            onKeyDown={onKeyDown}
          >
            <span className={styles.title}>{doc.title}</span>
          </button>
          {snippet ? (
            <span className={styles.description} data-testid="document-snippet">
              <SnippetText snippet={snippet} />
            </span>
          ) : (
            doc.description !== "" && <span className={styles.description}>{doc.description}</span>
          )}
          <span className={styles.meta}>
            {where !== "" && (
              <>
                <Icon name="repository" size={12} />
                <span className={styles.where}>{where}</span>
              </>
            )}
            {harness && <span className={styles.part}>{harness}</span>}
            <span className={styles.part}>{formatTimeAgo(doc.updated_at)}</span>
            <StatusChip status={doc.status} />
            {doc.archived && <span className={styles.badge}>{t("library.archived_badge")}</span>}
            <span className={styles.version}>{t("library.version", { n: doc.current_version })}</span>
          </span>
        </div>
        <div className={styles.actions} ref={menuRootRef}>
          <button
            type="button"
            className={`${styles.action} ${doc.pinned ? styles.actionOn : ""}`}
            tabIndex={tabIndex}
            aria-pressed={doc.pinned}
            aria-label={`${pinLabel}: ${doc.title}`}
            title={pinLabel}
            onClick={() => onTogglePinned(doc.id, !doc.pinned)}
          >
            <Icon name="pin" size={14} />
          </button>
          <button
            type="button"
            className={styles.action}
            tabIndex={tabIndex}
            aria-haspopup="menu"
            aria-expanded={menuOpen}
            aria-label={t("library.menu", { title: doc.title })}
            title={t("library.more")}
            onClick={() => setMenuOpen((v) => !v)}
          >
            <Icon name="more" size={14} />
          </button>
          {menuOpen && (
            <MenuSurface
              className={styles.menu}
              focusOnOpen
              onClose={() => setMenuOpen(false)}
              aria-label={t("library.menu", { title: doc.title })}
            >
              <MenuItem
                icon={<Icon name="pin" size={14} />}
                onSelect={choose(() => onTogglePinned(doc.id, !doc.pinned))}
              >
                {pinLabel}
              </MenuItem>
              <MenuItem
                icon={<Icon name="archive" size={14} />}
                onSelect={choose(() => onToggleArchived(doc.id, !doc.archived))}
              >
                {doc.archived ? t("library.unarchive") : t("library.archive")}
              </MenuItem>
              <MenuItem
                icon={<Icon name="open-external" size={14} />}
                onSelect={choose(() => onOpenInBrowser(doc.id))}
              >
                {t("library.open_in_browser")}
              </MenuItem>
            </MenuSurface>
          )}
        </div>
      </div>
    </li>
  );
}
