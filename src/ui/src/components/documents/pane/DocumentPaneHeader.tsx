import { useState } from "react";
import { useTranslation } from "react-i18next";
import { listDocumentVersions } from "../../../services/tauri/documents";
import type { DocumentRecord, DocumentVersion } from "../../../types/documents";
import { Button, Icon, MenuItem, MenuSection, type IconName } from "../../ui";
import { StatusChip } from "../status/StatusChip";
import { canAccept, isAcceptanceProposed } from "../status/statusModel";
import { PaneMenuButton } from "./PaneMenuButton";
import styles from "./DocumentPane.module.css";

export interface DocumentPaneHeaderProps {
  documentId: string;
  record: DocumentRecord | null;
  shown: number | null;
  latest: number | null;
  /** The pane covers the center view: show a back control instead of close. */
  full: boolean;
  /** Leave room for the macOS title-bar controls (full mode, sidebar hidden). */
  clearTitleBar: boolean;
  sourceOpen: boolean;
  titleId: string;
  onSelectVersion: (version: number) => void;
  onShowLatest: () => void;
  onHistory: () => void;
  onToggleSource: () => void;
  onOpenInBrowser: () => void;
  onExport: () => void;
  onTogglePinned: () => void;
  onToggleArchived: () => void;
  onClose: () => void;
  /** Mark the shown version accepted (offered only for the current version
   *  of a Draft or In review document). */
  onAccept: () => void;
  accepting: boolean;
}

function HeaderButton({
  icon,
  label,
  onClick,
  pressed,
  disabled,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  pressed?: boolean;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      className={styles.iconButton}
      aria-label={label}
      title={label}
      aria-pressed={pressed}
      disabled={disabled}
      onClick={onClick}
    >
      <Icon name={icon} />
    </button>
  );
}

export function DocumentPaneHeader({
  documentId,
  record,
  shown,
  latest,
  full,
  clearTitleBar,
  sourceOpen,
  titleId,
  onSelectVersion,
  onShowLatest,
  onHistory,
  onToggleSource,
  onOpenInBrowser,
  onExport,
  onTogglePinned,
  onToggleArchived,
  onClose,
  onAccept,
  accepting,
}: DocumentPaneHeaderProps) {
  const { t } = useTranslation("documents");
  const [versions, setVersions] = useState<DocumentVersion[] | null>(null);
  const [versionsError, setVersionsError] = useState(false);
  const ready = shown !== null;
  const newer = shown !== null && latest !== null && latest > shown;

  const loadVersions = () => {
    setVersions(null);
    setVersionsError(false);
    listDocumentVersions(documentId).then(setVersions, () => setVersionsError(true));
  };

  return (
    <>
      <header
      className={`${styles.header} ${clearTitleBar ? styles.clearTitleBar : ""}`}
      data-tauri-drag-region
    >
        {full && (
          <button type="button" className={styles.backButton} onClick={onClose}>
            <Icon name="arrow-left" />
            {t("pane.back")}
          </button>
        )}
        <Icon name="docs" className={styles.titleIcon} />
        <h2 id={titleId} className={styles.title} title={record?.title}>
          {record?.title ?? t("pane_title")}
        </h2>
        {ready && (
          <PaneMenuButton
            label={t("pane.version_menu", { version: shown })}
            triggerClassName={styles.versionChip}
            trigger={<span className={styles.mono}>{t("pane.version_chip", { version: shown })}</span>}
            onOpen={loadVersions}
          >
            {(close) => (
              <MenuSection title={t("pane.versions")}>
                {versionsError && (
                  <MenuItem disabled>{t("pane.versions_error")}</MenuItem>
                )}
                {!versionsError && versions === null && (
                  <MenuItem disabled>{t("pane.versions_loading")}</MenuItem>
                )}
                {versions?.map((v) => (
                  <MenuItem
                    key={v.id}
                    aria-current={v.number === shown ? "true" : undefined}
                    icon={v.number === shown ? <Icon name="check" /> : <span />}
                    description={v.change_summary ?? undefined}
                    onSelect={() => {
                      close();
                      onSelectVersion(v.number);
                    }}
                  >
                    {v.number === latest
                      ? t("pane.version_item_current", { version: v.number })
                      : t("pane.version_item", { version: v.number })}
                  </MenuItem>
                ))}
              </MenuSection>
            )}
          </PaneMenuButton>
        )}
        {record && ready && (
          <StatusChip status={record.status} className={styles.statusChip} />
        )}
        {isAcceptanceProposed(record) && (
          <span className={styles.proposed} data-testid="document-proposed">
            {t("lifecycle.acceptance_requested")}
          </span>
        )}
        <div className={styles.actions}>
          {canAccept(record, shown) && (
            <Button
              size="sm"
              variant="secondary"
              disabled={accepting}
              onClick={onAccept}
              data-testid="document-accept"
            >
              {accepting ? t("lifecycle.accepting") : t("lifecycle.accept")}
            </Button>
          )}
          <HeaderButton icon="history" label={t("pane.history")} onClick={onHistory} />
          <HeaderButton
            icon="code"
            label={t("pane.view_source")}
            pressed={sourceOpen}
            disabled={!ready}
            onClick={onToggleSource}
          />
          <HeaderButton
            icon="open-external"
            label={t("pane.open_in_browser")}
            disabled={!ready}
            onClick={onOpenInBrowser}
          />
          <PaneMenuButton
            label={t("pane.more")}
            triggerClassName={styles.iconButton}
            trigger={<Icon name="more" />}
          >
            {(close) => (
              <>
                <MenuItem
                  icon={<Icon name="save" />}
                  disabled={!ready}
                  onSelect={() => {
                    close();
                    onExport();
                  }}
                >
                  {t("pane.export_html")}
                </MenuItem>
                <MenuItem
                  icon={<Icon name="pin" />}
                  disabled={record === null}
                  onSelect={() => {
                    close();
                    onTogglePinned();
                  }}
                >
                  {record?.pinned ? t("pane.unpin") : t("pane.pin")}
                </MenuItem>
                <MenuItem
                  icon={<Icon name="archive" />}
                  disabled={record === null}
                  onSelect={() => {
                    close();
                    onToggleArchived();
                  }}
                >
                  {record?.archived ? t("pane.unarchive") : t("pane.archive")}
                </MenuItem>
              </>
            )}
          </PaneMenuButton>
          {!full && <HeaderButton icon="close" label={t("pane_close")} onClick={onClose} />}
        </div>
      </header>
      {newer && (
        <div className={styles.newerBar}>
          <button
            type="button"
            className={styles.newer}
            onClick={onShowLatest}
            data-testid="document-pane-newer"
          >
            {t("pane.newer_available", { version: latest })}
          </button>
        </div>
      )}
    </>
  );
}
