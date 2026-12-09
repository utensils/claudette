import { Fragment } from "react";
import { useTranslation } from "react-i18next";
import type { DiffRow } from "../../../types/documents";
import { clipLine, gapAfter, gapBefore, gapBetween } from "./reviewModel";
import styles from "./Review.module.css";

const SIGN: Record<DiffRow["op"], string> = { eq: " ", ins: "+", del: "−" };

/**
 * The rows of a diff. Every line is document content and untrusted: it goes
 * into the page as a text node and nothing else, so markup or script text in
 * a document shows as characters. Rows past `MAX_LINE_CHARS` are cut. The
 * unchanged runs between hunks are already collapsed by the core.
 */
export function DiffLines({
  hunks,
  oldLines,
  newLines,
}: {
  hunks: readonly (readonly DiffRow[])[];
  oldLines: number;
  newLines: number;
}) {
  const { t } = useTranslation("documents");
  const before = hunks.length > 0 ? gapBefore(hunks[0]) : 0;
  const after = hunks.length > 0 ? gapAfter(hunks[hunks.length - 1], oldLines, newLines) : 0;
  return (
    <div className={styles.diff} role="table" aria-label={t("review.collapsed_note")} data-testid="review-diff">
      {before > 0 && <GapRow count={before} />}
      {hunks.map((hunk, h) => (
        <Fragment key={h}>
          {h > 0 && (
            <GapRow count={gapBetween(hunks[h - 1], hunk)} />
          )}
          {hunk.map((row, i) => {
            const { shown, omitted } = clipLine(row.text);
            return (
              <div
                key={i}
                role="row"
                className={`${styles.diffRow} ${
                  row.op === "ins" ? styles.diffIns : row.op === "del" ? styles.diffDel : ""
                }`}
                data-op={row.op}
              >
                <span role="cell" className={styles.diffNum}>{row.old_line ?? ""}</span>
                <span role="cell" className={styles.diffNum}>{row.new_line ?? ""}</span>
                <span role="cell" className={styles.diffSign} aria-hidden="true">{SIGN[row.op]}</span>
                <span role="cell" className={styles.diffText}>
                  {shown}
                  {omitted > 0 && (
                    <span className={styles.diffOmitted}>{t("review.line_truncated", { count: omitted })}</span>
                  )}
                </span>
              </div>
            );
          })}
        </Fragment>
      ))}
      {after > 0 && <GapRow count={after} />}
    </div>
  );
}

function GapRow({ count }: { count: number }) {
  const { t } = useTranslation("documents");
  return (
    <div role="row" className={styles.diffGap}>
      <span role="cell">{count > 0 ? t("review.collapsed_gap", { count }) : t("review.collapsed_note")}</span>
    </div>
  );
}
