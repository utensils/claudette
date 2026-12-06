import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { setAppSetting } from "../../services/tauri";
import { Icon, MenuSection, SegmentedControl, Surface } from "../ui";
import {
  activeFilterCount,
  SIDEBAR_GROUP_BYS,
  SIDEBAR_SORT_BYS,
  toggleRepoInFilter,
  type SidebarGroupBy,
  type SidebarSortBy,
} from "../../utils/sidebarView";
import { FilterSwitchRow } from "./FilterSwitchRow";
import sidebarStyles from "./Sidebar.module.css";
import styles from "./WorkspaceViewMenu.module.css";

export const WORKSPACE_VIEW_MENU_ID = "workspace-filter-menu";

type Submenu = "projects" | "sort" | "display";

const GROUP_LABEL_KEYS = {
  none: "view_group_none",
  agent: "view_group_agent",
  pr: "view_group_pr",
  project: "view_group_project",
} as const satisfies Record<SidebarGroupBy, string>;

const SORT_LABEL_KEYS = {
  activity: "view_sort_activity",
  recent: "view_sort_recent",
  name: "view_sort_name",
  manual: "view_sort_manual",
} as const satisfies Record<SidebarSortBy, string>;

/** One element per keyboard stop, top to bottom: submenu rows, their
 *  open items, the group-by control's selected segment, and the switches. */
function navStops(panel: HTMLElement): HTMLElement[] {
  return Array.from(panel.querySelectorAll<HTMLElement>('[data-view-nav], [role="switch"]'))
    .map((el) =>
      el.dataset.viewNav === "segmented"
        ? el.querySelector<HTMLElement>('[role="radio"][tabindex="0"]')
        : el,
    )
    .filter((el): el is HTMLElement => el !== null && !el.hasAttribute("disabled"));
}

/**
 * The sidebar's view menu, opened from the filter button in its header:
 * which projects to show, grouping, sort, what each row shows, and the
 * visibility filters. Submenus expand inline. Arrow keys move between
 * rows, Right opens a submenu and Left closes it, Escape closes the open
 * submenu and then the menu, and focus returns to what opened it.
 */
export function WorkspaceViewMenu() {
  const { t } = useTranslation("sidebar");
  const repositories = useAppStore((s) => s.repositories);
  const groupBy = useAppStore((s) => s.sidebarGroupBy);
  const setGroupBy = useAppStore((s) => s.setSidebarGroupBy);
  const sortBy = useAppStore((s) => s.sidebarSortBy);
  const setSortBy = useAppStore((s) => s.setSidebarSortBy);
  const repoFilter = useAppStore((s) => s.sidebarRepoFilter);
  const setRepoFilter = useAppStore((s) => s.setSidebarRepoFilter);
  const showArchived = useAppStore((s) => s.sidebarShowArchived);
  const setShowArchived = useAppStore((s) => s.setSidebarShowArchived);
  const hideSleeping = useAppStore((s) => s.sidebarHideSleeping);
  const setHideSleeping = useAppStore((s) => s.setSidebarHideSleeping);
  const hideBaseBranch = useAppStore((s) => s.sidebarHideBaseBranch);
  const setHideBaseBranch = useAppStore((s) => s.setSidebarHideBaseBranch);
  const showTurnCount = useAppStore((s) => s.sidebarShowTurnCount);
  const setShowTurnCount = useAppStore((s) => s.setSidebarShowTurnCount);
  const showPrTag = useAppStore((s) => s.sidebarShowPrTag);
  const setShowPrTag = useAppStore((s) => s.setSidebarShowPrTag);
  const showBranch = useAppStore((s) => s.sidebarShowBranch);
  const setShowBranch = useAppStore((s) => s.setSidebarShowBranch);
  const showRunningCommands = useAppStore((s) => s.showSidebarRunningCommands);
  const setShowRunningCommands = useAppStore((s) => s.setShowSidebarRunningCommands);
  const addToast = useAppStore((s) => s.addToast);

  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState<Submenu | null>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLElement | null>(null);
  const triggerRefs = useRef<Partial<Record<Submenu, HTMLButtonElement | null>>>({});
  // Focus the first item of a submenu once it has rendered.
  const focusFirstItemOf = useRef<Submenu | null>(null);

  const localRepos = useMemo(
    () => repositories.filter((r) => !r.remote_connection_id),
    [repositories],
  );
  const localRepoIds = useMemo(() => localRepos.map((r) => r.id), [localRepos]);

  const filterCount = activeFilterCount({ repoFilter, showArchived, hideSleeping, hideBaseBranch });

  const close = useCallback((restoreFocus: boolean) => {
    setOpen(false);
    setExpanded(null);
    if (restoreFocus) buttonRef.current?.focus();
  }, []);

  // Click outside closes the menu; submenus render inside it.
  useEffect(() => {
    if (!open) return;
    const onMouseDown = (e: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) close(false);
    };
    document.addEventListener("mousedown", onMouseDown);
    return () => document.removeEventListener("mousedown", onMouseDown);
  }, [open, close]);

  // Focus the first row on open.
  useEffect(() => {
    if (!open || !panelRef.current) return;
    navStops(panelRef.current)[0]?.focus();
  }, [open]);

  useEffect(() => {
    const target = focusFirstItemOf.current;
    if (!target || expanded !== target || !panelRef.current) return;
    focusFirstItemOf.current = null;
    panelRef.current
      .querySelector<HTMLElement>(`[data-submenu="${target}"] [data-view-nav]`)
      ?.focus();
  }, [expanded]);

  const openSubmenu = (id: Submenu) => {
    focusFirstItemOf.current = id;
    setExpanded(id);
  };

  const collapseSubmenu = (id: Submenu) => {
    setExpanded(null);
    triggerRefs.current[id]?.focus();
  };

  const toggleSubmenu = (id: Submenu) => {
    if (expanded === id) collapseSubmenu(id);
    else openSubmenu(id);
  };

  const moveFocus = (delta: 1 | -1) => {
    const panel = panelRef.current;
    if (!panel) return;
    const stops = navStops(panel);
    if (stops.length === 0) return;
    const current = stops.findIndex(
      (el) => el === document.activeElement || el.contains(document.activeElement),
    );
    const next =
      current === -1
        ? delta === 1
          ? 0
          : stops.length - 1
        : (current + delta + stops.length) % stops.length;
    stops[next].focus();
  };

  // Capture phase, so Up/Down move between rows even inside the group-by
  // control (which would otherwise take them as its own arrow keys), and
  // Escape never reaches the app's global Escape handling.
  const onKeyDownCapture = (e: KeyboardEvent<HTMLElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      e.stopPropagation();
      moveFocus(e.key === "ArrowDown" ? 1 : -1);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (expanded) collapseSubmenu(expanded);
      else close(true);
    }
  };

  const onKeyDown = (e: KeyboardEvent<HTMLElement>) => {
    if (e.defaultPrevented) return;
    const target = e.target as HTMLElement;
    const trigger = target.dataset.submenuTrigger as Submenu | undefined;
    if (e.key === "ArrowRight" && trigger) {
      e.preventDefault();
      openSubmenu(trigger);
      return;
    }
    const inside = target.closest<HTMLElement>("[data-submenu]")?.dataset.submenu as
      | Submenu
      | undefined;
    if (e.key === "ArrowLeft" && inside) {
      e.preventDefault();
      collapseSubmenu(inside);
    }
  };

  const setRunningCommands = async (next: boolean) => {
    // The same setting, persisted the same way, as Settings > Appearance.
    setShowRunningCommands(next);
    try {
      await setAppSetting("show_sidebar_running_commands", next ? "true" : "false");
    } catch (err) {
      setShowRunningCommands(!next);
      addToast(t("view_setting_save_failed", { error: String(err) }));
    }
  };

  const projectsValue =
    repoFilter === "all"
      ? t("view_all_projects")
      : repoFilter.length === 1
        ? (localRepos.find((r) => r.id === repoFilter[0])?.name ?? t("view_projects_count", { count: 1 }))
        : t("view_projects_count", { count: repoFilter.length });

  const submenuRow = (id: Submenu, label: string, value: string | null) => (
    <button
      type="button"
      ref={(el) => {
        triggerRefs.current[id] = el;
      }}
      className={styles.row}
      data-view-nav=""
      data-submenu-trigger={id}
      aria-haspopup="menu"
      aria-expanded={expanded === id}
      aria-controls={expanded === id ? `${WORKSPACE_VIEW_MENU_ID}-${id}` : undefined}
      onClick={() => toggleSubmenu(id)}
    >
      <span className={styles.rowLabel}>{label}</span>
      {value && <span className={styles.rowValue}>{value}</span>}
      <Icon
        name={expanded === id ? "chevron-down" : "chevron-right"}
        size={16}
        className={styles.chevron}
      />
    </button>
  );

  const submenu = (id: Submenu, label: string, children: ReactNode) =>
    expanded === id && (
      <div
        id={`${WORKSPACE_VIEW_MENU_ID}-${id}`}
        role="menu"
        aria-label={label}
        className={styles.submenu}
        data-submenu={id}
      >
        {children}
      </div>
    );

  const checkItem = (
    key: string,
    role: "menuitemcheckbox" | "menuitemradio",
    label: string,
    checked: boolean,
    onSelect: () => void,
  ) => (
    <button
      key={key}
      type="button"
      role={role}
      aria-checked={checked}
      className={styles.item}
      data-view-nav=""
      onClick={onSelect}
    >
      <span className={styles.check} aria-hidden="true">
        {checked && <Icon name="check" size={16} />}
      </span>
      <span className={styles.itemLabel}>{label}</span>
    </button>
  );

  const groupLabelId = `${WORKSPACE_VIEW_MENU_ID}-group-label`;

  return (
    <div className={sidebarStyles.filterDropdown} ref={rootRef}>
      <button
        ref={buttonRef}
        type="button"
        className={sidebarStyles.filterToggle}
        onClick={() => (open ? close(false) : setOpen(true))}
        title={t("filter_workspaces")}
        aria-label={
          filterCount > 0
            ? t("filter_workspaces_active", { count: filterCount })
            : t("filter_workspaces")
        }
        aria-haspopup="dialog"
        aria-expanded={open}
        aria-controls={WORKSPACE_VIEW_MENU_ID}
      >
        <Icon name="filter" size={14} />
        {filterCount > 0 && (
          <span className={styles.badge} aria-hidden="true" data-testid="view-filter-count">
            {filterCount}
          </span>
        )}
      </button>
      {open && (
        <Surface
          level={3}
          shadow="md"
          ref={(el) => {
            panelRef.current = el;
          }}
          id={WORKSPACE_VIEW_MENU_ID}
          role="dialog"
          aria-label={t("workspace_filters_aria")}
          className={styles.panel}
          onKeyDownCapture={onKeyDownCapture}
          onKeyDown={onKeyDown}
        >
          <div className={styles.section}>
            {submenuRow("projects", t("view_projects"), projectsValue)}
            {submenu(
              "projects",
              t("view_projects"),
              <>
                {checkItem("all", "menuitemcheckbox", t("view_all_projects"), repoFilter === "all", () =>
                  setRepoFilter("all"),
                )}
                {localRepos.map((repo) =>
                  checkItem(
                    repo.id,
                    "menuitemcheckbox",
                    repo.name,
                    repoFilter !== "all" && repoFilter.includes(repo.id),
                    () => setRepoFilter(toggleRepoInFilter(repoFilter, repo.id, localRepoIds)),
                  ),
                )}
              </>,
            )}
            <div className={styles.segmentedRow}>
              <span id={groupLabelId} className={styles.rowLabel}>
                {t("filter_group_by")}
              </span>
              <div data-view-nav="segmented" className={styles.segmentedWrap}>
                <SegmentedControl
                  size="sm"
                  aria-labelledby={groupLabelId}
                  value={groupBy}
                  onChange={setGroupBy}
                  options={SIDEBAR_GROUP_BYS.map((value) => ({
                    value,
                    label: t(GROUP_LABEL_KEYS[value]),
                  }))}
                />
              </div>
            </div>
            {submenuRow("sort", t("view_sort_by"), t(SORT_LABEL_KEYS[sortBy]))}
            {submenu(
              "sort",
              t("view_sort_by"),
              SIDEBAR_SORT_BYS.map((value) =>
                checkItem(value, "menuitemradio", t(SORT_LABEL_KEYS[value]), sortBy === value, () => {
                  setSortBy(value);
                  collapseSubmenu("sort");
                }),
              ),
            )}
            {submenuRow("display", t("view_row_display"), null)}
            {submenu(
              "display",
              t("view_row_display"),
              <>
                {checkItem("turns", "menuitemcheckbox", t("view_row_turn_count"), showTurnCount, () =>
                  setShowTurnCount(!showTurnCount),
                )}
                {checkItem(
                  "commands",
                  "menuitemcheckbox",
                  t("view_row_running_commands"),
                  showRunningCommands,
                  () => void setRunningCommands(!showRunningCommands),
                )}
                {checkItem("pr", "menuitemcheckbox", t("view_row_pr_tag"), showPrTag, () =>
                  setShowPrTag(!showPrTag),
                )}
                {checkItem("branch", "menuitemcheckbox", t("view_row_branch"), showBranch, () =>
                  setShowBranch(!showBranch),
                )}
              </>,
            )}
          </div>
          <MenuSection title={t("view_filters")} className={styles.filters}>
            <FilterSwitchRow
              label={t("filter_show_archived")}
              checked={showArchived}
              onChange={setShowArchived}
            />
            <FilterSwitchRow
              label={t("filter_hide_sleeping")}
              checked={hideSleeping}
              onChange={setHideSleeping}
            />
            <FilterSwitchRow
              label={t("filter_hide_base_branch")}
              checked={hideBaseBranch}
              onChange={setHideBaseBranch}
            />
          </MenuSection>
        </Surface>
      )}
    </div>
  );
}
