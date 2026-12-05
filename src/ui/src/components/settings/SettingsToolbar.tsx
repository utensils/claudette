import { useEffect, useRef } from "react";
import { Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import { FilterChip, SegmentedControl } from "../ui";
import styles from "./SettingsToolbar.module.css";

export type SettingsScope = "all" | "repo";

interface SettingsToolbarProps {
  query: string;
  onQueryChange: (next: string) => void;
  modifiedOnly: boolean;
  onModifiedOnlyChange: (next: boolean) => void;
  modifiedTotal: number;
  /** Present only on sections with per-repository storage (decision D1). */
  /** Focus the field when Settings opens (the hint advertises the shortcut). */
  autoFocusSearch?: boolean;
  scope?: {
    value: SettingsScope;
    onChange: (next: SettingsScope) => void;
    repoName: string;
  };
}

const isMac = typeof navigator !== "undefined" && /mac/i.test(navigator.platform ?? "");

/** Search field, modified filter and (where it applies) the repository scope. */
export function SettingsToolbar({
  query,
  onQueryChange,
  modifiedOnly,
  onModifiedOnlyChange,
  modifiedTotal,
  scope,
  autoFocusSearch = false,
}: SettingsToolbarProps) {
  const { t } = useTranslation("settings");
  const input = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (autoFocusSearch) input.current?.focus();
    // Only on mount: opening Settings, not every section change.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div className={styles.toolbar}>
      <div className={styles.search}>
        <Search size={14} className={styles.searchIcon} aria-hidden="true" />
        <input
          ref={input}
          type="search"
          className={styles.input}
          value={query}
          aria-label={t("search_label")}
          placeholder={t("search_placeholder")}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && query !== "") {
              e.preventDefault();
              e.stopPropagation();
              onQueryChange("");
            }
          }}
          autoComplete="off"
          spellCheck={false}
        />
        <span className={styles.hint} aria-hidden="true">
          {isMac ? "⌘ ," : "Ctrl ,"}
        </span>
      </div>
      {scope && (
        <SegmentedControl<SettingsScope>
          aria-label={t("scope_label")}
          value={scope.value}
          onChange={scope.onChange}
          options={[
            { value: "all", label: t("scope_all_repositories") },
            { value: "repo", label: <span className={styles.mono}>{scope.repoName}</span> },
          ]}
        />
      )}
      <FilterChip
        mode="toggle"
        selected={modifiedOnly}
        onSelect={() => onModifiedOnlyChange(!modifiedOnly)}
        count={modifiedTotal}
      >
        {t("filter_modified_only")}
      </FilterChip>
    </div>
  );
}
