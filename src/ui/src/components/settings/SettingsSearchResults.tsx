import { useTranslation } from "react-i18next";
import { Button, Surface } from "../ui";
import {
  countResults,
  isResettable,
  type SearchResultGroup,
} from "./registry";
import styles from "./SettingsSearchResults.module.css";

interface SettingsSearchResultsProps {
  groups: readonly SearchResultGroup[];
  /** Open a section; `settingId` highlights the row once it is on screen. */
  onOpen: (sectionId: string, settingId?: string) => void;
  onReset: (settingId: string) => void;
  modifiedOnly: boolean;
}

/** Search hits grouped by path ("Agents › New chat defaults"). */
export function SettingsSearchResults({
  groups,
  onOpen,
  onReset,
  modifiedOnly,
}: SettingsSearchResultsProps) {
  const { t } = useTranslation("settings");
  const total = countResults(groups);

  return (
    <section aria-label={t("search_results_label")} className={styles.results}>
      <span className={styles.count} role="status">
        {total > 0
          ? t("search_results_count", { count: total, sections: groups.length })
          : modifiedOnly
            ? t("filter_modified_empty")
            : t("search_no_results")}
      </span>
      {groups.map((group) => (
        <Surface key={group.sectionId} level={2} className={styles.card}>
          <div className={styles.path}>{group.path}</div>
          {group.sectionMatch && (
            <div className={styles.row}>
              <button type="button" className={styles.main} onClick={() => onOpen(group.sectionId)}>
                <span className={styles.label}>{group.path.split(" › ").pop()}</span>
              </button>
            </div>
          )}
          {group.rows.map((row) => (
            <div key={row.def.id} className={styles.row}>
              <button
                type="button"
                className={styles.main}
                onClick={() => onOpen(group.sectionId, row.def.id)}
              >
                <span className={styles.text}>
                  <span className={styles.label}>
                    {row.label}
                    {row.modified && <span className={styles.tag}>{t("row_modified")}</span>}
                  </span>
                  {row.description && <span className={styles.description}>{row.description}</span>}
                </span>
                <span className={styles.value}>{row.value}</span>
              </button>
              {row.modified && isResettable(row.def) && (
                <Button
                  variant="ghost"
                  size="sm"
                  className={styles.reset}
                  onClick={() => onReset(row.def.id)}
                  aria-label={t("row_reset_aria", { label: row.label })}
                >
                  {t("row_reset")}
                </Button>
              )}
            </div>
          ))}
        </Surface>
      ))}
    </section>
  );
}
