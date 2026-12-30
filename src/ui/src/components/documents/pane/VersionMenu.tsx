import { useTranslation } from "react-i18next";
import type { DocumentVersion } from "../../../types/documents";
import { Icon, MenuItem, MenuSection } from "../../ui";
import { PaneMenuButton } from "./PaneMenuButton";
import styles from "./DocumentPane.module.css";

export interface VersionMenuProps {
  /** Newest first; `null` while they load. */
  versions: readonly DocumentVersion[] | null | "error";
  shown: number;
  latest: number | null;
  align?: "start" | "end";
  onOpen?: () => void;
  onSelect: (version: number) => void;
}

/** The version chip of a document header and the menu it opens. */
export function VersionMenu({ versions, shown, latest, align, onOpen, onSelect }: VersionMenuProps) {
  const { t } = useTranslation("documents");
  return (
    <PaneMenuButton
      label={t("pane.version_menu", { version: shown })}
      triggerClassName={styles.versionChip}
      trigger={<span className={styles.mono}>{t("pane.version_chip", { version: shown })}</span>}
      align={align}
      onOpen={onOpen}
    >
      {(close) => (
        <MenuSection title={t("pane.versions")}>
          {versions === "error" && <MenuItem disabled>{t("pane.versions_error")}</MenuItem>}
          {versions === null && <MenuItem disabled>{t("pane.versions_loading")}</MenuItem>}
          {Array.isArray(versions) &&
            versions.map((v: DocumentVersion) => (
              <MenuItem
                key={v.id}
                aria-current={v.number === shown ? "true" : undefined}
                icon={v.number === shown ? <Icon name="check" /> : <span />}
                description={v.change_summary ?? undefined}
                onSelect={() => {
                  close();
                  onSelect(v.number);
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
  );
}
