import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, Icon, SegmentedControl, ToggleChip } from "../../ui";
import type {
  DocumentsFilters,
  DocumentsUpdatedFilter,
  DocumentsViewMode,
} from "../../../stores/slices/documentsSlice";
import type { DocumentFacets, DocumentStatus } from "../../../types/documents";
import { DOCUMENT_STATUSES, statusKey } from "../status/statusModel";
import { entryLabel, harnessLabel, hasActiveFilters, workspaceChoices } from "./libraryModel";
import styles from "./LibraryFilters.module.css";

/** Typing waits this long before the list is searched. */
export const SEARCH_DEBOUNCE_MS = 200;

const UPDATED_CHOICES: Exclude<DocumentsUpdatedFilter, "any">[] = ["day", "week", "month"];

export interface LibraryFiltersProps {
  filters: DocumentsFilters;
  facets: DocumentFacets;
  view: DocumentsViewMode;
  /** Whether results are ranked by match instead of by update time. */
  ranked: boolean;
  onChange: (patch: Partial<DocumentsFilters>) => void;
  onReset: () => void;
  onViewChange: (view: DocumentsViewMode) => void;
}

/** The search box and filters. The box debounces into `onChange`; every
 *  choice lists only values some document has (`facets`). */
export function LibraryFilters({
  filters,
  facets,
  view,
  ranked,
  onChange,
  onReset,
  onViewChange,
}: LibraryFiltersProps) {
  const { t } = useTranslation("documents");
  const [text, setText] = useState(filters.query);
  // The query last sent up, so an outside change (a reset) replaces the
  // text but our own debounced echo does not.
  const sent = useRef(filters.query);
  const onChangeRef = useRef(onChange);
  useEffect(() => {
    onChangeRef.current = onChange;
  });

  useEffect(() => {
    if (filters.query !== sent.current) {
      sent.current = filters.query;
      setText(filters.query);
    }
  }, [filters.query]);

  useEffect(() => {
    if (text === sent.current) return;
    const timer = setTimeout(() => {
      sent.current = text;
      onChangeRef.current({ query: text });
    }, SEARCH_DEBOUNCE_MS);
    return () => clearTimeout(timer);
  }, [text]);

  const workspaces = workspaceChoices(facets, filters.repositoryId);
  const active = hasActiveFilters(filters) || text.trim() !== "";

  return (
    <div className={styles.bar}>
      <label className={styles.search}>
        <Icon name="search" size={14} />
        <input
          type="search"
          className={styles.searchInput}
          value={text}
          placeholder={t("library.search_placeholder")}
          aria-label={t("library.search_label")}
          onChange={(e) => setText(e.target.value)}
        />
      </label>

      <select
        className={styles.select}
        aria-label={t("library.filter_repository")}
        value={filters.repositoryId ?? ""}
        onChange={(e) =>
          // The workspace choice belongs to a repository: drop it with the repository.
          onChange({ repositoryId: e.target.value || null, workspaceId: null })
        }
      >
        <option value="">{t("library.all_repositories")}</option>
        {facets.repositories.map((r) => (
          <option key={r.id} value={r.id}>
            {entryLabel(r)}
          </option>
        ))}
      </select>

      <select
        className={styles.select}
        aria-label={t("library.filter_workspace")}
        value={filters.workspaceId ?? ""}
        onChange={(e) => onChange({ workspaceId: e.target.value || null })}
      >
        <option value="">{t("library.all_workspaces")}</option>
        {workspaces.map((w) => (
          <option key={w.id} value={w.id}>
            {entryLabel(w)}
          </option>
        ))}
      </select>

      <select
        className={styles.select}
        aria-label={t("library.filter_made_by")}
        value={filters.harness ?? ""}
        onChange={(e) => onChange({ harness: e.target.value || null })}
      >
        <option value="">{t("library.anyone")}</option>
        {facets.harnesses.map((h) => (
          <option key={h} value={h}>
            {harnessLabel(h)}
          </option>
        ))}
      </select>

      <select
        className={styles.select}
        aria-label={t("library.filter_tag")}
        value={filters.tag ?? ""}
        onChange={(e) => onChange({ tag: e.target.value || null })}
      >
        <option value="">{t("library.any_tag")}</option>
        {facets.tags.map((tag) => (
          <option key={tag} value={tag}>
            {tag}
          </option>
        ))}
      </select>

      <select
        className={styles.select}
        aria-label={t("lifecycle.filter_status")}
        value={filters.status ?? ""}
        onChange={(e) => onChange({ status: (e.target.value || null) as DocumentStatus | null })}
      >
        <option value="">{t("lifecycle.any_status")}</option>
        {DOCUMENT_STATUSES.map((status) => (
          <option key={status} value={status}>
            {t(statusKey(status))}
          </option>
        ))}
      </select>

      <select
        className={styles.select}
        aria-label={t("library.filter_updated")}
        value={filters.updated}
        onChange={(e) => onChange({ updated: e.target.value as DocumentsUpdatedFilter })}
      >
        <option value="any">{t("library.any_time")}</option>
        {UPDATED_CHOICES.map((u) => (
          <option key={u} value={u}>
            {t(`library.updated_${u}`)}
          </option>
        ))}
      </select>

      <ToggleChip
        pressed={filters.pinned}
        onPressedChange={(pinned) => onChange({ pinned })}
      >
        {t("library.filter_pinned")}
      </ToggleChip>
      <ToggleChip
        pressed={filters.archived}
        onPressedChange={(archived) => onChange({ archived })}
      >
        {t("library.filter_archived")}
      </ToggleChip>

      {active && (
        <Button variant="ghost" size="sm" onClick={onReset}>
          {t("library.clear_filters")}
        </Button>
      )}

      <span className={styles.trailing}>
        <span className={styles.sort}>
          <Icon name="sort" size={14} />
          {ranked ? t("library.sort_relevance") : t("library.sort_recent")}
        </span>
        <SegmentedControl<DocumentsViewMode>
          aria-label={t("library.view")}
          size="sm"
          value={view}
          onChange={onViewChange}
          options={[
            {
              value: "grid",
              label: <Icon name="dashboard" size={14} />,
              ariaLabel: t("library.view_grid"),
            },
            {
              value: "list",
              label: <Icon name="lines" size={14} />,
              ariaLabel: t("library.view_list"),
            },
          ]}
        />
      </span>
    </div>
  );
}
