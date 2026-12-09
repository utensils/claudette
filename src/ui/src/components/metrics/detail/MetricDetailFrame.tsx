import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Button, FilterChip, FilterChipGroup, Icon, LoadingLabel, SegmentedControl } from "../../ui";
import { cx } from "../../ui/cx";
import { ModalMascotState } from "../../modals/ModalMascotState";
import { StackedDailyBars } from "../primitives/StackedDailyBars";
import { rangeLabelKey } from "../../dashboard/format";
import { cellText, isEmptyCell, rowsForDay, rowsForFilter, toCsv, visibleColumns } from "./detailTable";
import {
  DETAIL_RANGES,
  type DetailColumn,
  type DetailRange,
  type DetailRow,
  type MetricDetailData,
  type MetricDetailLoader,
  type SplitOption,
} from "./types";
import styles from "./MetricDetailFrame.module.css";

export interface MetricDetailFrameProps {
  /** Big number for `initialRange` (the dashboard's value). */
  value: ReactNode;
  /** One or two context lines under the number, for `initialRange`. */
  context?: readonly ReactNode[];
  /** Starts at the dashboard's range; changing it never moves the dashboard. */
  initialRange: DetailRange;
  splitOptions: readonly SplitOption[];
  /** Fetches the chart and table for a range and split. Keep it stable. */
  load: MetricDetailLoader;
  columns: readonly DetailColumn[];
  /** Accessible name for the chart. */
  chartTitle: string;
  /** Legend totals and day labels. */
  formatValue?: (n: number) => string;
  onOpenSession: (row: DetailRow) => void;
  onClose: () => void;
}

type LoadState =
  | { status: "loading" }
  | { status: "error" }
  | { status: "ready"; data: MetricDetailData };

const PENDING = "—";

function rangeKey(range: DetailRange) {
  return range === "all" ? "range_all" : rangeLabelKey(range);
}

/**
 * The shared body of every dashboard metric's detail modal: the number
 * and its context, a range picker local to the modal, a "split by"
 * control, a stacked daily chart whose days filter the list, and a table
 * of sessions that open on click. Data comes from `load`; the frame
 * makes no IPC calls of its own.
 */
export function MetricDetailFrame({
  value,
  context = [],
  initialRange,
  splitOptions,
  load,
  columns,
  chartTitle,
  formatValue,
  onOpenSession,
  onClose,
}: MetricDetailFrameProps) {
  const { t } = useTranslation("dashboard");
  const [range, setRange] = useState<DetailRange>(initialRange);
  const [split, setSplit] = useState<string>(splitOptions[0]?.value ?? "");
  const [day, setDay] = useState<string | null>(null);
  const [filter, setFilter] = useState<string | null>(null);
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [copied, setCopied] = useState(false);
  const [copyFailed, setCopyFailed] = useState(false);
  const closeRef = useRef<HTMLButtonElement>(null);
  const splitLabelId = useId();
  const tableTitleId = useId();

  // Focus lands inside the dialog so Escape and Tab start from it.
  useEffect(() => {
    closeRef.current?.focus();
  }, []);

  useEffect(() => {
    let live = true;
    setState({ status: "loading" });
    setDay(null);
    setFilter(null);
    load({ range, split }).then(
      (data) => {
        if (live) setState({ status: "ready", data });
      },
      () => {
        if (live) setState({ status: "error" });
      },
    );
    // A newer range or split supersedes this answer.
    return () => {
      live = false;
    };
  }, [load, range, split]);

  useEffect(() => {
    if (!copied) return;
    const timer = window.setTimeout(() => setCopied(false), 1500);
    return () => window.clearTimeout(timer);
  }, [copied]);

  const data = state.status === "ready" ? state.data : null;
  const allRows = useMemo(() => data?.rows ?? [], [data]);
  const rows = useMemo(() => rowsForFilter(rowsForDay(allRows, day), filter), [allRows, day, filter]);
  // From the rows on screen: a day filter can empty a column.
  const shownColumns = useMemo(() => visibleColumns(columns, rows), [columns, rows]);

  // The dashboard's value only describes the dashboard's range.
  const atInitial = range === initialRange;
  const headValue = data?.value ?? (atInitial ? value : PENDING);
  const headContext = (data?.context ?? (atInitial ? context : [])).slice(0, 2);

  const copyCsv = async () => {
    try {
      await writeText(toCsv(shownColumns, rows));
      setCopyFailed(false);
      setCopied(true);
    } catch {
      setCopied(false);
      setCopyFailed(true);
    }
  };

  const onRowKey = (e: KeyboardEvent<HTMLTableRowElement>, row: DetailRow) => {
    if (e.key !== "Enter" && e.key !== " ") return;
    e.preventDefault();
    onOpenSession(row);
  };

  let chart: ReactNode;
  if (state.status === "loading") {
    chart = (
      <ModalMascotState pose="working">
        <LoadingLabel />
      </ModalMascotState>
    );
  } else if (state.status === "error") {
    chart = <p className={styles.note}>{t("detail_error")}</p>;
  } else if (state.data.unavailable) {
    chart = <ModalMascotState pose="idle">{state.data.unavailable}</ModalMascotState>;
  } else if (state.data.days.length === 0) {
    chart = <ModalMascotState pose="idle">{t("detail_empty")}</ModalMascotState>;
  } else {
    chart = (
      <StackedDailyBars
        series={state.data.series}
        days={state.data.days}
        marker={state.data.marker}
        average={state.data.average}
        title={chartTitle}
        selectedDate={day}
        onDayClick={(d) => setDay((cur) => (cur === d ? null : d))}
        formatValue={formatValue}
        legendTotals={state.data.legendTotals}
        minMax={state.data.chartMax}
      />
    );
  }

  return (
    <div className={styles.frame}>
      <div className={styles.top}>
        <div className={styles.headline}>
          <span className={styles.value} data-testid="detail-value">
            {headValue}
          </span>
          {headContext.map((line, i) => (
            <span key={i} className={styles.context}>
              {line}
            </span>
          ))}
        </div>
        <div className={styles.actions}>
          <SegmentedControl
            aria-label={t("range_label")}
            size="sm"
            value={range}
            onChange={setRange}
            options={DETAIL_RANGES.map((r) => ({ value: r, label: t(rangeKey(r)) }))}
          />
          <Button
            size="sm"
            variant="secondary"
            icon={<Icon name={copied ? "check" : "copy"} size={14} />}
            onClick={() => void copyCsv()}
            disabled={rows.length === 0}
          >
            {copied ? t("detail_copied") : t("detail_copy_csv")}
          </Button>
          {copyFailed && (
            <span className={styles.error} role="alert">
              {t("detail_copy_failed")}
            </span>
          )}
          <Button
            ref={closeRef}
            size="sm"
            variant="ghost"
            aria-label={t("detail_close")}
            onClick={onClose}
          >
            <Icon name="close" size={16} />
          </Button>
        </div>
      </div>

      {splitOptions.length > 0 && (
        <div className={styles.splitRow}>
          <span className={styles.label} id={splitLabelId}>
            {t("detail_split_by")}
          </span>
          <SegmentedControl
            aria-labelledby={splitLabelId}
            size="sm"
            value={split}
            onChange={setSplit}
            options={splitOptions}
          />
          {data && data.days.length > 0 && (
            <span className={styles.hint}>{t("detail_day_hint")}</span>
          )}
        </div>
      )}

      <div className={styles.chartSlot}>{chart}</div>

      {data?.beforeTable}

      <section className={styles.tableSection} aria-labelledby={tableTitleId} hidden={Boolean(data?.unavailable)}>
        <div className={styles.tableHead}>
          <h4 id={tableTitleId} className={styles.tableTitle}>
            {data?.tableTitle ?? t("detail_table_title")}
          </h4>
          {data && allRows.length > 0 && (
            <span className={styles.count}>
              {day || filter
                ? t("workspaces_shown", { shown: rows.length, total: allRows.length })
                : t("workspaces_shown", { shown: allRows.length, total: Math.max(data.rowTotal ?? 0, allRows.length) })}
            </span>
          )}
          {day && (
            <Button size="sm" variant="ghost" className={styles.clearDay} onClick={() => setDay(null)}>
              {t("detail_clear_day")}
            </Button>
          )}
        </div>
        {data?.filters && data.filters.options.length > 0 && (
          <FilterChipGroup aria-label={data.filters.label}>
            <FilterChip selected={filter === null} onSelect={() => setFilter(null)}>
              {data.filters.allLabel}
            </FilterChip>
            {data.filters.options.map((o) => (
              <FilterChip key={o.value} selected={filter === o.value} count={o.count} onSelect={() => setFilter(o.value)}>
                {o.label}
              </FilterChip>
            ))}
          </FilterChipGroup>
        )}
        {rows.length === 0 ? (
          <p className={styles.note}>{state.status === "loading" ? PENDING : t("detail_table_empty")}</p>
        ) : (
          <table className={styles.table}>
            <thead>
              <tr>
                {shownColumns.map((c) => (
                  <th key={c.key} scope="col" className={cx(c.numeric && styles.numeric)}>
                    {c.label}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => {
                // A deleted workspace or chat: listed, but nothing to open.
                const openable = row.openable !== false;
                return (
                  <tr
                    key={row.id}
                    className={cx(openable ? styles.row : styles.rowStatic)}
                    tabIndex={openable ? 0 : undefined}
                    data-row-id={row.id}
                    aria-disabled={openable ? undefined : true}
                    title={openable ? undefined : row.hint}
                    onClick={openable ? () => onOpenSession(row) : undefined}
                    onKeyDown={openable ? (e) => onRowKey(e, row) : undefined}
                  >
                    {shownColumns.map((c, i) => {
                      const raw = row.cells[c.key];
                      return (
                        <td key={c.key} className={cx(c.numeric && styles.numeric)}>
                          {isEmptyCell(raw) ? PENDING : cellText(c, raw)}
                          {i === 0 && !openable && row.hint && (
                            <span className={styles.rowHint}>{row.hint}</span>
                          )}
                        </td>
                      );
                    })}
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
        {data?.rowsCappedNote && (data.rowTotal ?? 0) > allRows.length && (
          <p className={styles.note} data-testid="detail-rows-capped">
            {data.rowsCappedNote}
          </p>
        )}
      </section>

      {data?.afterTable}
    </div>
  );
}
