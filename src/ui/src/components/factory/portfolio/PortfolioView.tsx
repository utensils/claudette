import { useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { AgentStatus, Button, LoadingLabel, ToggleChip } from "../../ui";
import { useAppStore } from "../../../stores/useAppStore";
import { formatUsd } from "../factoryModel";
import { sumOverview } from "../dashboard/factoriesTileModel";
import { isPriced, useFormatters } from "../dashboard/useFormatters";
import { formatDuration } from "../shared/duration";
import { Panel } from "../shared/Panel";
import { FactoriesTable } from "./FactoriesTable";
import { openFactoryOverview } from "./openFactoryOverview";
import {
  buildRows,
  countRows,
  filterRows,
  inboxSummary,
  sortRows,
  type PortfolioFormat,
  type SortKey,
  type SortState,
} from "./portfolioModel";
import { usePortfolio } from "./usePortfolio";
import styles from "./Portfolio.module.css";

/** A budget: whole dollars drop the cents ("$60"). */
function wholeUsd(amount: number, locale: string): string {
  if (!Number.isInteger(amount)) return formatUsd(amount, locale);
  try {
    return new Intl.NumberFormat(locale, {
      style: "currency",
      currency: "USD",
      minimumFractionDigits: 0,
      maximumFractionDigits: 0,
    }).format(amount);
  } catch {
    return `$${amount}`;
  }
}

const DEFAULT_SORT: SortState = { key: "attention", reversed: false };

export interface PortfolioViewProps {
  /** Show one project's factories only. */
  repositoryId?: string;
  /** Override the outer panel class (defaults to the dashboard margin). */
  className?: string;
}

/**
 * Every factory on one table: who is working and on what, what needs you,
 * health with its reason, and spend against budget. Sort and filter are UI
 * state only. A row opens that factory's Overview.
 */
export function PortfolioView({ repositoryId, className }: PortfolioViewProps) {
  const { t, i18n } = useTranslation("factoryPortfolio");
  const { t: tf } = useTranslation("factory");
  const locale = i18n.language;
  const { portfolio, error } = usePortfolio();
  const formatters = useFormatters();
  const repositories = useAppStore((s) => s.repositories);
  const tasksByFactory = useAppStore((s) => s.tasksByFactory);
  const runsByFactory = useAppStore((s) => s.runsByFactory);
  const openModal = useAppStore((s) => s.openModal);
  const [sort, setSort] = useState<SortState>(DEFAULT_SORT);
  const [needsYouOnly, setNeedsYouOnly] = useState(false);

  const fmt = useMemo<PortfolioFormat>(
    () => ({
      duration: (s) => formatDuration(s * 1000, tf, locale),
      pause: (s) => formatDuration(s * 1000, tf, locale, { days: true }),
      usd: (n) => formatUsd(n, locale),
    }),
    [tf, locale],
  );
  const budgetUsd = useMemo(() => (n: number) => wholeUsd(n, locale), [locale]);

  const all = useMemo(
    () =>
      buildRows(
        portfolio?.rows ?? [],
        {
          repositoryNames: new Map(repositories.map((r) => [r.id, r.name])),
          tasksByFactory,
          runsByFactory,
        },
        fmt,
        repositoryId,
      ),
    [portfolio, repositories, tasksByFactory, runsByFactory, fmt, repositoryId],
  );
  const counts = countRows(all);
  const inbox = useMemo(() => inboxSummary(all), [all]);
  const shown = useMemo(() => sortRows(filterRows(all, needsYouOnly), sort), [all, needsYouOnly, sort]);

  const onSort = (key: SortKey) =>
    setSort((s) => (s.key === key ? { key, reversed: !s.reversed } : { key, reversed: false }));
  const open = (id: string) => void openFactoryOverview(id);

  const listed = (portfolio?.rows ?? []).filter(
    (r) => all.some((a) => a.factoryId === r.factory_id),
  );
  const todayTotals = sumOverview(listed).today;
  const summary = [
    t("count_active", { count: counts.active }),
    counts.paused > 0 ? t("count_paused", { count: counts.paused }) : null,
    counts.notStarted > 0 ? t("count_not_started", { count: counts.notStarted }) : null,
    t("spend_today", {
      amount: isPriced(todayTotals) ? formatters.usd(todayTotals.cost, todayTotals.estimated_cost > 0) : t("none"),
    }),
  ]
    .filter(Boolean)
    .join(" · ");

  const named = inbox.perFactory.slice(0, 3).map((f) => t("inbox_in", { count: f.count, name: f.name }));
  if (inbox.perFactory.length > 3) named.push(t("inbox_more", { count: inbox.perFactory.length - 3 }));
  const list = named.join(", ");
  const target = inbox.target;

  return (
    <Panel
      title={repositoryId ? t("title_project") : t("title")}
      titleId="factories-portfolio-title"
      count={all.length > 0 ? summary : undefined}
      note={
        <span className={styles.actions}>
          {all.length > 0 && (
            <ToggleChip pressed={needsYouOnly} onPressedChange={setNeedsYouOnly}>
              {t("filter_needs_you")}
            </ToggleChip>
          )}
          <Button size="sm" onClick={() => openModal("createFactory", repositoryId ? { repoId: repositoryId } : {})}>
            {t("new_factory")}
          </Button>
        </span>
      }
      className={className ?? styles.panel}
    >
      {error && (
        <p className={styles.error} role="alert">
          {t("load_error", { message: error })}
        </p>
      )}
      {!portfolio && !error && (
        <p className={styles.note} role="status">
          <LoadingLabel />
        </p>
      )}
      {portfolio && all.length === 0 && <p className={styles.note}>{t("empty")}</p>}
      {all.length > 0 && (
        <>
          {shown.length === 0 ? (
            <p className={styles.note}>{t("filter_empty")}</p>
          ) : (
            <FactoriesTable
              rows={shown}
              sort={sort}
              onSort={onSort}
              onOpen={open}
              fmt={fmt}
              budgetUsd={budgetUsd}
              today={formatters.cost}
              showRepository={!repositoryId}
            />
          )}
          <div className={styles.inbox} data-testid="portfolio-inbox">
            {inbox.total > 0 && <AgentStatus state="needs-you" decorative />}
            <span className={styles.inboxText}>
              {inbox.total === 0
                ? t("inbox_none")
                : inbox.perFactory.length === 1
                  ? t("inbox_one_factory", { count: inbox.total, name: inbox.perFactory[0].name })
                  : t("inbox_many", { count: inbox.total, list })}
              {inbox.total > 0 && inbox.oldestSeconds != null && ` ${t("inbox_oldest", { duration: fmt.duration(inbox.oldestSeconds) })}`}
            </span>
            {target && (
              <Button size="sm" onClick={() => open(target)}>
                {t("review_them")}
              </Button>
            )}
          </div>
        </>
      )}
    </Panel>
  );
}
