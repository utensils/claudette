import { useState, type CSSProperties } from "react";
import type { ReviewRoundDetail } from "../../../types/factory";
import { AgentStatus } from "../../ui";
import { roundsTable, type LiveReport, type LedgerRow, type MergedCell, type ReviewerCell, type RoundRow } from "./roundsModel";
import { useDrawerFormat } from "./useDrawerFormat";
import styles from "./Drawer.module.css";

type Fmt = ReturnType<typeof useDrawerFormat>;

/** Reviewers past this many scroll sideways instead of squeezing. */
const WIDE_AFTER = 4;

/** A reviewer column's label: the default model adds nothing, so `codex/default` reads `codex`. */
export function reviewerColumnLabel(label: string): string {
  return label.replace(/\/default$/, "");
}

function cellText(cell: ReviewerCell, t: Fmt["t"]): { text: string; tone: "ok" | "bad" | null } {
  switch (cell.kind) {
    case "approve":
      return { text: t("rounds.cell_approve"), tone: "ok" };
    case "blocking":
      return {
        text: cell.category
          ? t("rounds.cell_blocking_category", { count: cell.count, category: cell.category })
          : t("rounds.cell_blocking", { count: cell.count }),
        tone: "bad",
      };
    case "changes":
      return { text: t("rounds.cell_changes"), tone: "bad" };
    case "reading":
      return { text: t("rounds.cell_reading"), tone: null };
    case "no_report":
      return { text: t("rounds.cell_no_report"), tone: null };
    case "none":
      return { text: "-", tone: null };
  }
}

function mergedText(m: MergedCell, t: Fmt["t"], td: Fmt["td"]): string {
  if (m.pending) return t("rounds.merged_pending");
  if (m.blocking === 0) return t("rounds.cell_approve");
  let text = t("rounds.cell_blocking", { count: m.blocking });
  if (m.sharedBy != null) {
    text += ` (${t(m.sharedBy === 2 ? "rounds.shared_two" : "rounds.shared_many", { shared: m.shared, n: m.sharedBy })})`;
  }
  if (m.onFixOfRound != null) return `${text}, ${t("rounds.on_fix_of", { round: m.onFixOfRound })}`;
  if (m.outcomes.length > 0) {
    const parts = m.outcomes.map((o) =>
      m.outcomes.length === 1 ? td(`rounds.outcome_${o.outcome}`) : `${o.count} ${td(`rounds.outcome_${o.outcome}`)}`,
    );
    return `${text} → ${parts.join(", ")}`;
  }
  return text;
}

function LedgerItem({ f }: { f: LedgerRow }) {
  const { t, td } = useDrawerFormat();
  return (
    <li className={styles.ledgerItem} data-finding-id={f.id}>
      <div className={styles.ledgerHead}>
        <span className={styles.mono}>{f.id}</span>
        {f.priority && <span className={styles.priority}>{f.priority}</span>}
        <code className={styles.mono}>{f.location}</code>
        <span className={styles.outcome} data-outcome={f.outcome}>
          {f.outcome === "open" && f.blocking === false ? t("rounds.not_blocking") : td(`rounds.outcome_${f.outcome}`)}
          {f.addressedAfter != null && ` · ${t("rounds.fixed_after", { round: f.addressedAfter })}`}
        </span>
      </div>
      {f.scenario && <div>{f.scenario}</div>}
      {f.raisedBy.length > 0 && <div>{t("rounds.raised_by", { who: f.raisedBy.join(", ") })}</div>}
      {f.dissent.map((d) => (
        <div key={d.reviewer} data-dissent={d.reviewer}>
          {d.dropped
            ? t("rounds.dissent_dropped", { who: d.reviewer })
            : t("rounds.dissent_lower", { who: d.reviewer, priority: d.priority ?? "" })}
          {d.reason ? `: ${d.reason}` : ""}
        </div>
      ))}
      {f.onFixCode && <div>{t("rounds.on_fix_code")}</div>}
      {f.reason && <div>{f.reason}</div>}
    </li>
  );
}

function RoundDetail({ row }: { row: RoundRow }) {
  const { t, usd } = useDrawerFormat();
  return (
    <div className={styles.ledger} data-round-ledger={row.round}>
      {row.leadTake && <p className={styles.note}>{t("ask.lead_take", { text: row.leadTake })}</p>}
      {row.ledger.length === 0 ? (
        <p className={styles.note}>{t("rounds.ledger_empty")}</p>
      ) : (
        <ul className={styles.ledgerList}>
          {row.ledger.map((f) => (
            <LedgerItem key={f.id} f={f} />
          ))}
        </ul>
      )}
      {(row.growth || row.cost != null) && (
        <div className={`${styles.numbers} ${styles.mono}`}>
          {row.growth && (
            <>
              <span>{t("ask.original")}</span>
              <span>{t("ask.lines", { count: row.growth.originalLines })}</span>
              <span>{t("ask.fixes")}</span>
              <span>{t("ask.lines", { count: row.growth.fixLines })}</span>
              <span>{t("ask.on_fix_code")}</span>
              <span>{t("ask.of", { n: row.growth.onFixCode, total: row.growth.blocking })}</span>
            </>
          )}
          {row.cost != null && (
            <>
              <span>{t("rounds.cost")}</span>
              <span>{usd(row.cost)}</span>
            </>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * One row per review round, one column per reviewer, then what the merge made
 * of them. A row opens to that round's findings ledger. Shown only for a task
 * with round records; an older task keeps the run history.
 */
export function ReviewRoundsTable({
  rounds,
  live,
}: {
  rounds: readonly ReviewRoundDetail[];
  /** Reports of reviewers still out, by run id. */
  live?: ReadonlyMap<string, LiveReport>;
}) {
  const { t, td } = useDrawerFormat();
  const [open, setOpen] = useState<number | null>(null);
  const table = roundsTable(rounds, live);
  if (!table) return null;
  const style = { "--reviewer-count": table.columns.length } as CSSProperties;
  const wide = table.columns.length > WIDE_AFTER;
  return (
    <div className={`${styles.rounds} ${wide ? styles.roundsWide : ""}`} data-rounds-table>
      <div className={`${styles.roundRow} ${styles.roundHead}`} style={style}>
        <span />
        <span />
        {table.columns.map((c) => (
          <span key={c} className={`${styles.mono} ${styles.roundCell}`} title={c} data-reviewer-column={c}>
            {reviewerColumnLabel(c)}
          </span>
        ))}
        <span className={styles.roundCell} title={t("rounds.merged")}>
          {t("rounds.merged")}
        </span>
      </div>
      {table.rows.map((row) => {
        const expanded = open === row.round;
        return (
          <div key={row.round} data-round-row={row.round} data-round-state={row.state}>
            <div className={styles.roundRow} style={style}>
              <AgentStatus state={row.state} />
              <button
                type="button"
                className={`${styles.mono} ${styles.roundToggle}`}
                aria-expanded={expanded}
                onClick={() => setOpen(expanded ? null : row.round)}
              >
                {t("rounds.round", { round: row.round })}
              </button>
              {row.cells.map((cell, i) => {
                const { text, tone } = cellText(cell, t);
                return (
                  <span
                    key={table.columns[i]}
                    className={tone === "ok" ? styles.verdictOk : tone === "bad" ? styles.verdictBad : styles.dim}
                  >
                    {text}
                  </span>
                );
              })}
              <span className={styles.dim}>{mergedText(row.merged, t, td)}</span>
            </div>
            {expanded && <RoundDetail row={row} />}
          </div>
        );
      })}
    </div>
  );
}
