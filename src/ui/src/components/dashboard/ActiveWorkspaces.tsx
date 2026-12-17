import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Button, FilterChip, FilterChipGroup, Icon, SegmentedControl } from "../ui";
import { useAppStore } from "../../stores/useAppStore";
import type { AgentStatusState } from "../../utils/agentStatusState";
import type { Model } from "../chat/modelRegistry";
import {
  filterEntries,
  groupCost,
  groupEntries,
  GROUP_BY_OPTIONS,
  STATUS_FILTERS,
  isGroupOpen,
  oldestAgeDays,
  statusFilterCounts,
  type DashboardEntry,
  type DashboardGroupBy,
  type DashboardStatusFilter,
} from "./dashboardModel";
import { rangeProseKey } from "./format";
import { formatCost } from "../../utils/format";
import { WorkspaceCard } from "./WorkspaceCard";
import styles from "./DashboardView.module.css";

const FILTER_KEY = {
  all: "filter_all",
  running: "filter_running",
  "needs-you": "filter_needs_you",
  review: "filter_review",
  failed: "filter_failed",
  idle: "filter_idle",
  sleeping: "filter_sleeping",
} as const satisfies Record<DashboardStatusFilter, string>;

const GROUP_KEY = {
  project: "group_project",
  status: "group_status",
  none: "group_none",
} as const satisfies Record<DashboardGroupBy, string>;

const SUMMARY_KEY: Partial<Record<AgentStatusState, "summary_running" | "summary_needs_you" | "summary_plan" | "summary_done" | "summary_stopped">> = {
  running: "summary_running",
  "needs-you": "summary_needs_you",
  plan: "summary_plan",
  done: "summary_done",
  stopped: "summary_stopped",
};

const STATE_KEY = {
  running: "agent_status_running",
  "needs-you": "agent_status_needs_you",
  plan: "agent_status_plan",
  done: "agent_status_done",
  stopped: "agent_status_stopped",
  idle: "agent_status_idle",
  waiting: "agent_status_waiting",
  sleeping: "agent_status_sleeping",
} as const satisfies Record<AgentStatusState, string>;

interface ActiveWorkspacesProps {
  entries: readonly DashboardEntry[];
  /** Repo ids in sidebar order, for project groups. */
  repoOrder: readonly string[];
  /** USD per workspace for the range, or null to hide costs. */
  costs: Record<string, number> | null;
  registry: readonly Model[];
  onOpen: (workspaceId: string) => void;
}

/** Search, status chips, group-by and the collapsible card groups. */
export function ActiveWorkspaces({ entries, repoOrder, costs, registry, onOpen }: ActiveWorkspacesProps) {
  const { t } = useTranslation("dashboard");
  const { t: tc } = useTranslation();
  const query = useAppStore((s) => s.dashboardQuery);
  const setQuery = useAppStore((s) => s.setDashboardQuery);
  const statusFilter = useAppStore((s) => s.dashboardStatusFilter);
  const setStatusFilter = useAppStore((s) => s.setDashboardStatusFilter);
  const groupBy = useAppStore((s) => s.dashboardGroupBy);
  const setGroupBy = useAppStore((s) => s.setDashboardGroupBy);
  const collapsed = useAppStore((s) => s.dashboardCollapsedGroups);
  const toggleCollapsed = useAppStore((s) => s.toggleDashboardGroupCollapsed);
  const clearFilters = useAppStore((s) => s.clearDashboardFilters);
  const range = useAppStore((s) => s.dashboardRange);
  const rangeText = t(rangeProseKey(range));

  const counts = useMemo(() => statusFilterCounts(entries, query), [entries, query]);
  const shown = useMemo(() => filterEntries(entries, query, statusFilter), [entries, query, statusFilter]);
  const groups = useMemo(() => groupEntries(shown, groupBy, repoOrder), [shown, groupBy, repoOrder]);
  const filtered = query.trim() !== "" || statusFilter !== "all";

  return (
    <section className={styles.workspaces} aria-labelledby="dashboard-workspaces">
      <div className={styles.toolbar}>
        <h2 id="dashboard-workspaces" className={styles.sectionTitle}>
          {t("workspaces_title")}{" "}
          <span className={styles.sectionCount}>
            {filtered ? t("workspaces_shown", { shown: shown.length, total: entries.length }) : entries.length}
          </span>
        </h2>
        <label className={styles.search}>
          <Icon name="search" size={14} className={styles.searchIcon} />
          <span className={styles.visuallyHidden}>{t("search_label")}</span>
          <input
            type="search"
            className={styles.searchInput}
            value={query}
            placeholder={t("search_placeholder")}
            onChange={(e) => setQuery(e.target.value)}
          />
        </label>
        <FilterChipGroup aria-label={t("status_filter_label")} className={styles.chips}>
          {STATUS_FILTERS.map((f) => (
            <FilterChip
              key={f}
              selected={statusFilter === f}
              onSelect={() => setStatusFilter(f)}
              count={counts[f]}
            >
              {t(FILTER_KEY[f])}
            </FilterChip>
          ))}
        </FilterChipGroup>
        <div className={styles.groupBy}>
          <span id="dashboard-group-by" className={styles.groupByLabel}>
            {t("group_by")}
          </span>
          <SegmentedControl
            aria-labelledby="dashboard-group-by"
            size="sm"
            value={groupBy}
            onChange={setGroupBy}
            options={GROUP_BY_OPTIONS.map((g) => ({ value: g, label: t(GROUP_KEY[g]) }))}
          />
        </div>
      </div>

      {groups.length === 0 && (
        <div className={styles.emptyFiltered}>
          <span>{t("empty_filtered")}</span>
          {filtered && (
            <Button size="sm" onClick={clearFilters}>
              {t("clear_filters")}
            </Button>
          )}
        </div>
      )}

      {groups.map((group) => {
        const collapseKey = `${groupBy}:${group.key}`;
        const open = isGroupOpen(groupBy, group.key, collapsed);
        const sleepingGroup = groupBy === "status" && group.key === "sleeping";
        const oldestDays = sleepingGroup ? oldestAgeDays(group.entries, Date.now()) : null;
        const total = groupCost(group.entries, costs);
        const titled = groupBy !== "none";
        const listId = `dashboard-group-${collapseKey}`;
        return (
          <div key={collapseKey} className={styles.group}>
            {titled && (
              <button
                type="button"
                className={styles.groupHeader}
                aria-expanded={open}
                aria-controls={listId}
                onClick={() => toggleCollapsed(collapseKey)}
              >
                <Icon name="chevron-down" size={14}
                  className={open ? styles.chevron : `${styles.chevron} ${styles.chevronClosed}`}
                />
                <span className={styles.groupTitle}>
                  {groupBy !== "status"
                    ? group.title
                    : group.title === "stopped"
                      ? // Same word as the chip that filters to this group.
                        t("filter_failed")
                      : tc(STATE_KEY[group.title as AgentStatusState])}
                </span>
                <span className={styles.groupCount}>{group.entries.length}</span>
                {groupBy === "project" && (
                  <span className={styles.groupSummary}>
                    {group.summary.map(({ status, count }) => {
                      const key = SUMMARY_KEY[status];
                      if (!key) return null;
                      return (
                        <span key={status} className={styles.groupSummaryItem}>
                          <AgentStatus state={status} decorative />
                          {t(key, { count })}
                        </span>
                      );
                    })}
                  </span>
                )}
                {sleepingGroup && (
                  <span className={styles.groupSummary}>
                    {oldestDays === null
                      ? t("group_sleeping_summary")
                      : t("group_sleeping_summary_oldest", { count: oldestDays })}
                  </span>
                )}
                {total !== null && (
                  <span className={styles.groupCost} title={t("group_cost_title", { range: rangeText })}>
                    {formatCost(total)}
                  </span>
                )}
              </button>
            )}
            {open && (
              <div id={listId} className={styles.grid}>
                {group.entries.map((entry) => (
                  <WorkspaceCard
                    key={entry.id}
                    workspaceId={entry.id}
                    status={entry.status}
                    showRepo={groupBy !== "project"}
                    cost={costs ? costs[entry.id] : undefined}
                    costTitle={t("card_cost_title", { range: rangeText })}
                    registry={registry}
                    onOpen={onOpen}
                  />
                ))}
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
}
