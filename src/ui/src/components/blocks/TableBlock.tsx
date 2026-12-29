import { useMemo, useState, type ReactNode } from "react";
import { useBlockT } from "./host";
import { LoadingLabelView } from "../ui/LoadingLabelView";
import { RichBlockError, RichBlockFrame } from "./RichBlockFrame";
import { formatNumber, formatSigned, withUnit } from "./format";
import { cellTone, isNumericColumn, nextSort, readCell, sortRows, toCsv } from "./tableData";
import { SourceLine } from "./SourceLine";
import { useSourceRows } from "./useSourceRows";
import type { CellValue, TableColumn, TableRow, TableSort, TableSpec } from "./types";
import styles from "./TableBlock.module.css";

function cellText(value: CellValue, col: TableColumn): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "number") {
    const text = col.tone ? formatSigned(value) : formatNumber(value);
    return withUnit(text, col.unit);
  }
  return String(value);
}

interface GridProps {
  spec: TableSpec;
  rows: TableRow[];
  sort: TableSort | undefined;
  onSort: (key: string, numeric: boolean) => void;
  numeric: Record<string, boolean>;
}

function Grid({ spec, rows, sort, onSort, numeric }: GridProps) {
  return (
    <div className={styles.scroll}>
      <table className={styles.table}>
        <thead>
          <tr>
            {spec.columns.map((col) => {
              const right = (col.align ?? (numeric[col.key] ? "right" : "left")) === "right";
              const dir = sort?.key === col.key ? sort.dir : null;
              return (
                <th
                  key={col.key}
                  scope="col"
                  className={right ? styles.right : undefined}
                  aria-sort={dir === "asc" ? "ascending" : dir === "desc" ? "descending" : "none"}
                >
                  <button
                    type="button"
                    className={styles.sortButton}
                    onClick={() => onSort(col.key, numeric[col.key])}
                  >
                    {col.label}
                    {dir && <span className={styles.sortMark} aria-hidden="true">{dir === "asc" ? "↑" : "↓"}</span>}
                  </button>
                </th>
              );
            })}
          </tr>
        </thead>
        <tbody>
          {rows.map((row, ri) => (
            <tr key={ri}>
              {spec.columns.map((col) => {
                const value = readCell(row, col.key);
                const isNum = numeric[col.key];
                const right = (col.align ?? (isNum ? "right" : "left")) === "right";
                const tone = cellTone(value, col.tone);
                const cls = [
                  right ? styles.right : "",
                  col.mono || isNum ? styles.mono : "",
                  tone === "good" ? styles.good : tone === "bad" ? styles.bad : "",
                ]
                  .filter(Boolean)
                  .join(" ");
                return (
                  <td key={col.key} className={cls || undefined}>
                    {cellText(value, col)}
                  </td>
                );
              })}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function TableBlock({ spec, fallback }: { spec: TableSpec; fallback: ReactNode }) {
  const t = useBlockT();
  const source = useSourceRows(spec);
  const [userSort, setUserSort] = useState<TableSort | undefined>(undefined);
  const [showAll, setShowAll] = useState(false);

  const sort =
    userSort && spec.columns.some((c) => c.key === userSort.key) ? userSort : spec.sort;

  const allRows = useMemo(
    () => (source.status === "ready" ? source.rows : spec.rows ?? []),
    [source, spec.rows],
  );
  const numeric = useMemo(
    () => Object.fromEntries(spec.columns.map((c) => [c.key, isNumericColumn(allRows, c.key)])),
    [spec.columns, allRows],
  );
  const sorted = useMemo(() => sortRows(allRows, sort), [allRows, sort]);

  if (source.status === "error") {
    return <RichBlockError kind="table" error={source.error} fallback={fallback} />;
  }

  const caption = spec.caption ?? t("rich_block_caption_table");
  if (source.status === "loading") {
    return (
      <RichBlockFrame kind="table" caption={caption} fallback={fallback}>
        <LoadingLabelView label={t("rich_block_loading_source", { path: spec.source ?? "" })} />
      </RichBlockFrame>
    );
  }

  const limited = spec.limit !== undefined && !showAll && sorted.length > spec.limit;
  const shown = limited ? sorted.slice(0, spec.limit) : sorted;
  const sortedCol = sort ? spec.columns.find((c) => c.key === sort.key) : undefined;
  const notes: string[] = [];
  if (source.status === "ready" && source.total > source.rows.length) {
    notes.push(t("rich_block_source_capped", { count: source.rows.length, total: source.total }));
  }
  if (source.status === "ready" && source.fileTruncated) notes.push(t("rich_block_source_truncated"));

  const footer = (
    <>
      {(limited || showAll) && (
        <span className={styles.count}>
          {t("rich_block_rows_shown", { shown: shown.length, total: sorted.length })}
        </span>
      )}
      {limited && (
        <button type="button" className={styles.link} onClick={() => setShowAll(true)}>
          {t("rich_block_show_all")}
        </button>
      )}
      {showAll && spec.limit !== undefined && sorted.length > spec.limit && (
        <button type="button" className={styles.link} onClick={() => setShowAll(false)}>
          {t("rich_block_show_fewer")}
        </button>
      )}
      {notes.map((note) => (
        <span key={note}>{note}</span>
      ))}
      {sortedCol && (
        <span className={styles.sortedBy}>{t("rich_block_sorted_by", { label: sortedCol.label })}</span>
      )}
      <SourceLine source={spec.source ?? spec.sourceLabel} asOf={spec.asOf} />
    </>
  );

  return (
    <RichBlockFrame
      kind="table"
      caption={caption}
      fallback={fallback}
      copyText={() => toCsv(spec.columns, sorted)}
      footer={footer}
    >
      {sorted.length === 0 ? (
        <div className={styles.empty}>{t("rich_block_empty_table")}</div>
      ) : (
        <Grid
          spec={spec}
          rows={shown}
          sort={sort}
          numeric={numeric}
          onSort={(key, isNum) => setUserSort(nextSort(sort, key, isNum))}
        />
      )}
    </RichBlockFrame>
  );
}
