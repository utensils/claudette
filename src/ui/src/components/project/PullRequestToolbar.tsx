import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon, SegmentedControl } from "../ui";
import type { PersonOption, PullRequestFilter, PullRequestQuery } from "./pullRequestModel";
import { formatTimeAgo } from "./timeAgo";
import styles from "./PullRequests.module.css";

const FILTERS = [
  { value: "open", labelKey: "pr_filter_all" },
  { value: "review", labelKey: "pr_filter_review" },
  { value: "mine", labelKey: "repo_scope_mine" },
] as const satisfies readonly { value: PullRequestFilter; labelKey: string }[];

/** How often the "Updated … ago" text is recomputed. */
const TICK_MS = 5_000;

export interface PullRequestToolbarProps {
  filter: PullRequestFilter;
  onFilter: (filter: PullRequestFilter) => void;
  /** Omitted while unknown. */
  counts: Record<PullRequestFilter, string | undefined>;
  query: PullRequestQuery;
  onQuery: (query: PullRequestQuery) => void;
  labels: readonly string[];
  people: readonly PersonOption[];
  currentUser: string | null | undefined;
  /** When the shown rows were fetched; omitted when there is nothing to date. */
  fetchedAt: string | undefined;
  loading: boolean;
  onRefresh: () => void;
}

export function PullRequestToolbar(props: PullRequestToolbarProps) {
  const { t } = useTranslation();
  const { query, onQuery, labels, people, currentUser } = props;
  // A selection that a refresh removed from the list stays selectable, so the
  // control never claims "any" while still filtering.
  const labelValues = query.label && !labels.includes(query.label) ? [...labels, query.label] : labels;
  const personValues =
    query.person && !people.some((p) => p.value === query.person)
      ? [...people, { value: query.person, name: query.person }]
      : people;

  return (
    <div className={styles.toolbar}>
      <SegmentedControl
        aria-label={t("pr_filter_group")}
        value={props.filter}
        onChange={props.onFilter}
        options={FILTERS.map((f) => ({
          value: f.value,
          label: (
            <>
              {t(f.labelKey)}
              {props.counts[f.value] !== undefined && (
                <span className={styles.count}>{props.counts[f.value]}</span>
              )}
            </>
          ),
        }))}
      />
      <select
        className={styles.select}
        aria-label={t("pr_filter_label")}
        value={query.label}
        onChange={(e) => onQuery({ ...query, label: e.target.value })}
      >
        <option value="">{t("pr_filter_label")}</option>
        {labelValues.map((name) => (
          <option key={name} value={name}>
            {name}
          </option>
        ))}
      </select>
      <select
        className={styles.select}
        aria-label={t("pr_filter_person")}
        value={query.person}
        onChange={(e) => onQuery({ ...query, person: e.target.value })}
      >
        <option value="">{t("pr_filter_person")}</option>
        {personValues.map((p) => (
          <option key={p.value} value={p.value}>
            {p.value === currentUser?.toLowerCase() ? t("pr_person_option_you", { name: p.name }) : p.name}
          </option>
        ))}
      </select>
      <label className={styles.search}>
        <Icon name="search" size={14} />
        <input
          type="search"
          aria-label={t("pr_search_label")}
          placeholder={t("pr_search_placeholder")}
          value={query.search}
          onChange={(e) => onQuery({ ...query, search: e.target.value })}
        />
      </label>
      <span className={styles.refresh}>
        {props.fetchedAt && <UpdatedAgo fetchedAt={props.fetchedAt} />}
        <button
          type="button"
          className={styles.iconButton}
          onClick={props.onRefresh}
          disabled={props.loading}
          title={t("repo_refresh")}
          aria-label={t("repo_prs_refresh")}
        >
          <Icon name="refresh" size={14} />
        </button>
      </span>
    </div>
  );
}

function UpdatedAgo({ fetchedAt }: { fetchedAt: string }) {
  const { t } = useTranslation();
  const [, setTick] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setTick((n) => n + 1), TICK_MS);
    return () => clearInterval(id);
  }, []);
  const age = formatAge(fetchedAt, (n) => t("time_ago_seconds", { n }));
  return age ? <span className={styles.sub}>{t("pr_updated_ago", { age })}</span> : null;
}

/** `formatTimeAgo`, but counting seconds under a minute. */
export function formatAge(iso: string, seconds: (n: number) => string): string {
  const elapsed = (Date.now() - Date.parse(iso)) / 1000;
  if (Number.isNaN(elapsed)) return "";
  return elapsed < 60 ? seconds(Math.max(0, Math.floor(elapsed))) : formatTimeAgo(iso);
}
