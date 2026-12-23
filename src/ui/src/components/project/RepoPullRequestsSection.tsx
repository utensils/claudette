import { memo, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { useRepoOpenPullRequests } from "../../hooks/useRepoOpenPullRequests";
import { useReviewChanges } from "../../hooks/useReviewChanges";
import type { PullRequest, PullRequestScope } from "../../types/plugin";
import { LoadingLabel, Surface } from "../ui";
import { FetchErrorNotice, Notice } from "./PullRequestNotices";
import { PullRequestRow } from "./PullRequestRow";
import { PullRequestToolbar } from "./PullRequestToolbar";
import {
  EMPTY_QUERY,
  authoredBy,
  filterPullRequests,
  hitFetchLimit,
  labelOptions,
  personOptions,
  type PullRequestFilter,
} from "./pullRequestModel";
import { resolveWorkspaceLink } from "./workspaceScmLink";
import styles from "./PullRequests.module.css";

/** Rows shown before "Show all". PRs that have a workspace always show. */
const DEFAULT_VISIBLE = 10;

/** One scope's payload, never another scope's shown while it loads. */
function useScopedPullRequests(repoId: string, scope: PullRequestScope, enabled = true) {
  const result = useRepoOpenPullRequests(enabled ? repoId : null, scope);
  const payload = result.payload?.scope === scope ? result.payload : undefined;
  return { ...result, payload };
}

export interface RepoPullRequestsSectionProps {
  repoId: string;
}

export const RepoPullRequestsSection = memo(function RepoPullRequestsSection({
  repoId,
}: RepoPullRequestsSectionProps) {
  const { t } = useTranslation();
  const [filter, setFilter] = useState<PullRequestFilter>("open");
  const [query, setQuery] = useState(EMPTY_QUERY);
  const [showAll, setShowAll] = useState(false);

  const open = useScopedPullRequests(repoId, "open");
  // Server-side, so that requests made to the user's teams count. Fetched even
  // while another filter is selected, to have its count.
  const review = useScopedPullRequests(repoId, "review_requested");
  const currentUser = open.payload?.current_user ?? review.payload?.current_user;
  // Without a login "Mine" can't be worked out here, so ask the provider.
  const needsMineScope = !!open.payload && !open.payload.unsupported && !currentUser;
  const mine = useScopedPullRequests(repoId, "mine", needsMineScope);

  const openRows = useMemo(() => open.payload?.pull_requests ?? [], [open.payload]);
  const reviewNumbers = useMemo(
    () => new Set(review.payload?.pull_requests.map((pr) => pr.number)),
    [review.payload],
  );
  const myRows = useMemo(
    () => (currentUser ? authoredBy(openRows, currentUser) : (mine.payload?.pull_requests ?? [])),
    [currentUser, openRows, mine.payload],
  );

  const source = filter === "review" ? review : filter === "mine" && !currentUser ? mine : open;
  const payload = source.payload;
  const rows: PullRequest[] = useMemo(
    () => (filter === "mine" ? myRows : (payload?.pull_requests ?? [])),
    [filter, myRows, payload],
  );
  const filtered = useMemo(() => filterPullRequests(rows, query), [rows, query]);

  const workspaceScmLinks = useAppStore((s) => s.workspaceScmLinks);
  const workspaces = useAppStore((s) => s.workspaces);
  const visible = useMemo(
    () =>
      showAll
        ? filtered
        : filtered.filter(
            (pr, index) =>
              index < DEFAULT_VISIBLE ||
              resolveWorkspaceLink(workspaceScmLinks, workspaces, {
                repoId,
                kind: "pr",
                number: pr.number,
              }) !== null,
          ),
    [filtered, showAll, workspaceScmLinks, workspaces, repoId],
  );

  const fetched = useMemo(
    () => [...openRows, ...(review.payload?.pull_requests ?? []), ...myRows],
    [openRows, review.payload, myRows],
  );
  const changes = useReviewChanges(
    repoId,
    fetched,
    `${open.payload?.fetched_at ?? ""}|${review.payload?.fetched_at ?? ""}`,
  );

  const countOf = (from: typeof open.payload, n: number) =>
    !from || from.unsupported || (from.error && n === 0)
      ? undefined
      : hitFetchLimit(from)
        ? `${n}+`
        : String(n);
  const counts = {
    open: countOf(open.payload, openRows.length),
    review: countOf(review.payload, review.payload?.pull_requests.length ?? 0),
    mine: countOf(currentUser ? open.payload : mine.payload, myRows.length),
  };

  const refresh = () => {
    void open.refresh();
    void review.refresh();
    if (needsMineScope) void mine.refresh();
  };
  const selectFilter = (next: PullRequestFilter) => {
    setFilter(next);
    setShowAll(false);
  };

  const filtering = !!(query.search.trim() || query.label || query.person);

  const emptyState = () => {
    if (filter !== "review") {
      return (
        <p className={styles.message}>
          {filter === "mine" ? t("pr_none_mine") : t("repo_prs_none_open")}
        </p>
      );
    }
    const others = open.payload?.pull_requests.length ?? 0;
    const moreKey =
      open.payload && hitFetchLimit(open.payload) ? "pr_other_open_at_least" : "pr_other_open";
    return (
      <Notice
        title={t("pr_none_to_review_title")}
        lines={others === 0 ? [] : [t(moreKey, { count: others })]}
        action={t("pr_show_all_open")}
        onAction={() => selectFilter("open")}
      />
    );
  };

  const body = () => {
    if (open.payload?.unsupported) {
      return <p className={styles.message}>{t("repo_prs_unsupported")}</p>;
    }
    if (!payload) {
      return (
        <p className={styles.message}>
          <LoadingLabel />
        </p>
      );
    }
    // Rows can be cached yet all filtered out by "Mine", so staleness is
    // judged on what was fetched.
    const cached = payload.pull_requests.length > 0;
    const errorNotice = payload.error ? (
      <FetchErrorNotice
        error={payload.error}
        provider={payload.provider}
        staleSince={cached ? payload.fetched_at : null}
        onRetry={refresh}
      />
    ) : null;
    if (rows.length === 0) {
      if (errorNotice && !cached) return errorNotice;
      return (
        <>
          {errorNotice}
          {emptyState()}
        </>
      );
    }
    return (
      <>
        {errorNotice}
        {filtered.length === 0 ? (
          <Notice
            title={t("pr_no_match_title")}
            lines={[]}
            action={t("pr_clear_filters")}
            onAction={() => setQuery(EMPTY_QUERY)}
          />
        ) : (
          // Focusable so the keyboard can scroll it at narrow widths.
          <div
            className={styles.scroll}
            role="region"
            aria-label={t("pr_table_label")}
            tabIndex={0}
          >
            <table className={styles.table}>
              <thead>
                <tr>
                  <th scope="col" className={styles.colTitle}>{t("pr_col_title")}</th>
                  <th scope="col">{t("pr_col_people")}</th>
                  <th scope="col">{t("pr_col_review")}</th>
                  <th scope="col">{t("pr_col_updated")}</th>
                  <th scope="col">{t("pr_col_workspace")}</th>
                </tr>
              </thead>
              <tbody>
                {visible.map((pr) => (
                  <PullRequestRow
                    key={pr.number}
                    repoId={repoId}
                    pr={pr}
                    currentUser={currentUser}
                    inReviewQueue={reviewNumbers.has(pr.number)}
                    changes={changes}
                  />
                ))}
              </tbody>
            </table>
          </div>
        )}
        {(visible.length < filtered.length || hitFetchLimit(payload)) && (
          <div className={styles.footer}>
            {visible.length < filtered.length && (
              <button type="button" className={styles.textButton} onClick={() => setShowAll(true)}>
                {t("repo_show_all", { count: filtered.length })}
              </button>
            )}
            {hitFetchLimit(payload) && (
              <span className={styles.sub}>
                {t("pr_hit_limit", { count: payload.pull_requests.length })}
              </span>
            )}
          </div>
        )}
      </>
    );
  };

  return (
    // A <section>: the tab panel strips the border off a bare <div> child.
    <Surface as="section" className={styles.panel} aria-label={t("project_tab_pull_requests")}>
      {!open.payload?.unsupported && (
        <PullRequestToolbar
          filter={filter}
          onFilter={selectFilter}
          counts={counts}
          query={query}
          onQuery={setQuery}
          labels={labelOptions(rows)}
          people={personOptions(rows)}
          currentUser={currentUser}
          fetchedAt={
            payload && (!payload.error || payload.pull_requests.length > 0)
              ? payload.fetched_at
              : undefined
          }
          loading={source.loading}
          onRefresh={refresh}
        />
      )}
      {filtering && payload && rows.length > 0 && (
        <span className={styles.srOnly} role="status">
          {t("pr_match_count", { count: filtered.length })}
        </span>
      )}
      {body()}
    </Surface>
  );
});
