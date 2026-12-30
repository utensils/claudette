import type { Ref } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../../stores/useAppStore";
import type { DocumentRecord, DocumentVersion } from "../../../types/documents";
import { Button, Icon, MenuItem } from "../../ui";
import { PaneMenuButton } from "../pane/PaneMenuButton";
import { VersionMenu } from "../pane/VersionMenu";
import { useDocumentSharing } from "../sharing/useDocumentSharing";
import { StatusChip } from "../status/StatusChip";
import { canAccept } from "../status/statusModel";
import styles from "./ReviewHeader.module.css";

export interface ReviewHeaderProps {
  record: DocumentRecord;
  versions: readonly DocumentVersion[];
  /** The version on screen (the newer side of a comparison). */
  shown: number;
  /** Little room: the accept button uses its short label. */
  narrow: boolean;
  panelOpen: boolean;
  panelId: string;
  panelButtonRef: Ref<HTMLButtonElement>;
  onTogglePanel: () => void;
  onBack: () => void;
  onSelectVersion: (version: number) => void;
  onAccept: () => void;
  accepting: boolean;
  onExport: () => void;
  onOpenInBrowser: () => void;
  onToggleArchived: () => void;
}

/** The review view's one header row. */
export function ReviewHeader({
  record,
  versions,
  shown,
  narrow,
  panelOpen,
  panelId,
  panelButtonRef,
  onTogglePanel,
  onBack,
  onSelectVersion,
  onAccept,
  accepting,
  onExport,
  onOpenInBrowser,
  onToggleArchived,
}: ReviewHeaderProps) {
  const { t } = useTranslation("documents");
  const sidebarVisible = useAppStore((s) => s.sidebarVisible);
  const sharing = useDocumentSharing(record.id, shown);
  const title = record.title || t("review.untitled");
  const acceptLabel = narrow ? t("review.accept_short") : t("lifecycle.accept");

  return (
    <>
      <header
        className={`${styles.header} ${sidebarVisible ? "" : styles.clearTitleBar}`}
        data-tauri-drag-region
      >
        <button
          type="button"
          className={styles.iconButton}
          aria-label={t("review.back")}
          title={t("review.back")}
          onClick={onBack}
        >
          <Icon name="arrow-left" />
        </button>
        <h2 className={styles.title} title={title}>
          {title}
        </h2>
        <VersionMenu
          versions={versions}
          shown={shown}
          latest={record.current_version}
          align="start"
          onSelect={onSelectVersion}
        />
        <StatusChip status={record.status} className={styles.fixed} />
        {record.archived && <span className={styles.badge}>{t("review.archived_badge")}</span>}
        <div className={styles.actions}>
          {canAccept(record, shown, record.id) && (
            <Button
              size="sm"
              variant="primary"
              disabled={accepting}
              onClick={onAccept}
              title={t("lifecycle.accept")}
              data-testid="document-accept"
            >
              {accepting ? t("lifecycle.accepting") : acceptLabel}
            </Button>
          )}
          <button
            ref={panelButtonRef}
            type="button"
            className={styles.iconButton}
            aria-label={t("review.panel_toggle")}
            title={t("review.panel_toggle")}
            aria-expanded={panelOpen}
            aria-controls={panelOpen ? panelId : undefined}
            onClick={onTogglePanel}
            data-testid="review-panel-toggle"
          >
            <Icon name="rail" />
          </button>
          <PaneMenuButton
            label={t("pane.more")}
            triggerClassName={styles.iconButton}
            trigger={<Icon name="more" />}
          >
            {(close) => (
              <>
                <MenuItem
                  icon={<Icon name="save" />}
                  onSelect={() => {
                    close();
                    onExport();
                  }}
                >
                  {t("review.export")}
                </MenuItem>
                <MenuItem
                  icon={<Icon name="open-external" />}
                  onSelect={() => {
                    close();
                    onOpenInBrowser();
                  }}
                >
                  {t("review.open_in_browser")}
                </MenuItem>
                <MenuItem
                  icon={<Icon name="archive" />}
                  onSelect={() => {
                    close();
                    onToggleArchived();
                  }}
                >
                  {record.archived ? t("review.unarchive") : t("review.archive")}
                </MenuItem>
                {sharing.menuItems(close)}
              </>
            )}
          </PaneMenuButton>
        </div>
      </header>
      {sharing.dialogs}
    </>
  );
}
