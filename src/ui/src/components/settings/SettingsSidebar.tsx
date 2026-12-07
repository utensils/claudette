import { Fragment } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { RepoIcon } from "../shared/RepoIcon";
import { BoundedScrollPane } from "../shared/BoundedScrollPane";
import {
  SETTINGS_GROUPS,
  asTranslate,
  SETTINGS_SECTIONS,
  sectionsInGroup,
  type SettingsGroupId,
} from "./registry";
import styles from "./SettingsNav.module.css";
import { Icon } from "../ui";

/** Every non-repository section id, in nav order (group by group). */
export function getAppSections() {
  return SETTINGS_GROUPS.flatMap((g) => sectionsInGroup(g.id)).map((s) => ({ id: s.id }));
}

/** Nav sections for one group, in display order. Exported for tests. */
export function navSectionIds(group: SettingsGroupId): string[] {
  return sectionsInGroup(group).map((s) => s.id);
}

export function SettingsSidebar({
  modifiedCounts = {},
}: {
  /** Modified setting count per section id; shown (mono, muted) when above 0. */
  modifiedCounts?: Record<string, number>;
}) {
  const { t } = useTranslation(["common", "settings"]);
  const tr = asTranslate(t);
  const settingsSection = useAppStore((s) => s.settingsSection);
  const setSettingsSection = useAppStore((s) => s.setSettingsSection);
  const closeSettings = useAppStore((s) => s.closeSettings);
  const repositories = useAppStore((s) => s.repositories);

  // The unscoped section ("general" while nothing is picked) reads as active.
  const activeId = settingsSection ?? "general";

  const item = (id: string, label: string) => {
    const active = activeId === id;
    const count = modifiedCounts[id] ?? 0;
    return (
      <button
        key={id}
        type="button"
        className={active ? styles.itemActive : styles.item}
        aria-current={active ? "page" : undefined}
        onClick={() => setSettingsSection(id)}
      >
        <span className={styles.itemName}>{label}</span>
        {count > 0 && (
          <span
            className={styles.count}
            aria-label={t("settings:nav_modified_count_aria", { count })}
          >
            {count}
          </span>
        )}
      </button>
    );
  };

  return (
    <nav className={styles.nav} aria-label={t("settings:settings_title")}>
      <div className={styles.header}>
        <button type="button" className={styles.backLink} onClick={closeSettings}>
          <Icon name="arrow-left" size={14} aria-hidden="true" />
          <span>{t("common:back_to_app")}</span>
        </button>
      </div>
      <BoundedScrollPane className={styles.scroll}>
        {SETTINGS_GROUPS.map((group) => (
          <div key={group.id} className={styles.group}>
            <span className={styles.groupLabel}>{tr(`settings:${group.labelKey}`)}</span>
            {SETTINGS_SECTIONS.filter((s) => s.group === group.id).map((s) => (
              <Fragment key={s.id}>
                {item(s.id, tr(`settings:${s.labelKey}`))}
                {s.id === "git" && (
                  <RepositoryEntries
                    repositories={repositories}
                    activeId={activeId}
                    onPick={setSettingsSection}
                    label={t("settings:group_repositories")}
                  />
                )}
              </Fragment>
            ))}
          </div>
        ))}
      </BoundedScrollPane>
    </nav>
  );
}

function RepositoryEntries({
  repositories,
  activeId,
  onPick,
  label,
}: {
  repositories: { id: string; name: string; icon?: string | null }[];
  activeId: string;
  onPick: (id: string) => void;
  label: string;
}) {
  if (repositories.length === 0) return null;
  return (
    <>
      <span className={styles.subLabel}>{label}</span>
      {repositories.map((repo) => {
        const sectionId = `repo:${repo.id}`;
        const active = activeId === sectionId;
        return (
          <button
            key={repo.id}
            type="button"
            className={active ? styles.repoItemActive : styles.repoItem}
            aria-current={active ? "page" : undefined}
            onClick={() => onPick(sectionId)}
          >
            {repo.icon && <RepoIcon icon={repo.icon} size={14} className={styles.repoIcon} />}
            <span className={styles.itemName}>{repo.name}</span>
          </button>
        );
      })}
    </>
  );
}
