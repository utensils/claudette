import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button, LoadingLabel, SegmentedControl } from "../../ui";
import { DocumentFrame, type DocumentSelection } from "../DocumentFrame";
import { DocumentSelectionBar, type AskTarget } from "../../chat/documents/DocumentSelectionBar";
import { DiffLines } from "./DiffLines";
import { LazyFrame } from "./LazyFrame";
import { useDiff } from "./useDiff";
import { renderableRows, type CompareMode, type ReviewSelection } from "./reviewModel";
import type { DocumentDiff } from "../../../types/documents";
import styles from "./Review.module.css";

export interface ReviewCenterProps {
  documentId: string;
  title: string;
  selection: ReviewSelection;
  current: number;
  mode: CompareMode;
  onModeChange: (mode: CompareMode) => void;
  /** Show the current version, whatever it becomes. */
  onShowCurrent: () => void;
  /** Leave the comparison, on its newer side. */
  onStopComparing: () => void;
  /** Who "Ask about this" asks about text selected in the document. */
  ask: AskTarget;
}

/** The page: one version in its frame, or a comparison in one of
 *  three modes. Only the active mode mounts anything: no frame in the two
 *  diff modes, one for a single version, two (each lazy) side by side. A
 *  slim bar tops a comparison or an older version, and nothing else. */
export function ReviewCenter({
  documentId,
  title,
  selection,
  current,
  mode,
  onModeChange,
  onShowCurrent,
  onStopComparing,
  ask,
}: ReviewCenterProps) {
  const { t } = useTranslation("documents");
  const { from, to } = selection;
  const comparing = from !== null;
  // The `+N −M` of side by side is over HTML lines, like the revision cards (D7).
  const diff = useDiff(documentId, from, to, mode === "text" ? "text" : "html", comparing);

  // Text selected in the document. It belongs to one version's frame, which
  // does not report a cleared selection when it is replaced.
  const [selected, setSelected] = useState<DocumentSelection | null>(null);
  useEffect(() => setSelected(null), [documentId, from, to]);
  const onSelection = useCallback(
    (next: DocumentSelection) => setSelected(next.quote === "" ? null : next),
    [],
  );

  return (
    <section className={styles.center} aria-label={comparing ? t("review.comparing", { from, to }) : t("review.showing", { n: to })}>
      {comparing ? (
        <div className={styles.centerBar} data-testid="review-bar">
          <span className={styles.centerRange}>{t("review.comparing", { from, to })}</span>
          {diff.status === "ready" && <Stats diff={diff.diff} />}
          <span className={styles.centerSpacer} />
          <SegmentedControl<CompareMode>
            size="sm"
            aria-label={t("review.mode_label")}
            value={mode}
            onChange={onModeChange}
            options={[
              { value: "text", label: t("review.mode_text") },
              { value: "html", label: t("review.mode_html") },
              { value: "side", label: t("review.mode_side") },
            ]}
          />
          <Button size="sm" variant="ghost" onClick={onStopComparing}>
            {t("review.stop_comparing")}
          </Button>
        </div>
      ) : to !== current ? (
        <div className={styles.centerBar} data-testid="review-bar">
          <span>{t("review.older_version", { n: to, current })}</span>
          <span className={styles.centerSpacer} />
          <Button size="sm" variant="ghost" onClick={onShowCurrent}>
            {t("review.show_current", { n: current })}
          </Button>
        </div>
      ) : null}

      <div className={styles.centerBody}>
        {!comparing && (
          <div className={styles.frameBox}>
            <DocumentFrame
              documentId={documentId}
              version={to}
              title={t("review.frame_title", { title, n: to })}
              onSelection={onSelection}
            />
            {selected !== null && (
              <div className={styles.selectionSlot} data-testid="review-selection-slot">
                <DocumentSelectionBar
                  selection={selected}
                  shown={{ documentId, version: to, title }}
                  dismiss={() => setSelected(null)}
                  target={ask}
                />
              </div>
            )}
          </div>
        )}

        {comparing && mode === "side" && (
          <div className={styles.sideBySide}>
            <figure className={styles.sidePane}>
              <figcaption className={styles.sideCaption}>{t("review.side_from", { n: from })}</figcaption>
              <LazyFrame documentId={documentId} version={from} title={t("review.frame_title", { title, n: from })} />
            </figure>
            <figure className={styles.sidePane}>
              <figcaption className={styles.sideCaption}>{t("review.side_to", { n: to })}</figcaption>
              <LazyFrame documentId={documentId} version={to} title={t("review.frame_title", { title, n: to })} />
            </figure>
          </div>
        )}

        {comparing && mode !== "side" && (
          <div className={styles.diffScroll}>
            {diff.status === "loading" && <LoadingLabel label={t("review.diff_loading")} />}
            {diff.status === "error" && (
              <p className={styles.error} role="alert">
                {t("review.diff_failed", { message: diff.message })}
              </p>
            )}
            {diff.status === "ready" && (
              <DiffBody
                diff={diff.diff}
                htmlChanged={diff.htmlChanged}
                from={from}
                to={to}
                mode={mode}
                onViewHtml={() => onModeChange("html")}
              />
            )}
          </div>
        )}
      </div>
    </section>
  );
}

function Stats({ diff }: { diff: DocumentDiff }) {
  const { t } = useTranslation("documents");
  return (
    <span
      className={styles.stats}
      aria-label={t("review.stats_aria", { added: diff.stats.added, removed: diff.stats.removed })}
      data-testid="review-stats"
    >
      <span className={styles.statAdded}>+{diff.stats.added}</span>{" "}
      <span className={styles.statRemoved}>{"−"}{diff.stats.removed}</span>
    </span>
  );
}

function DiffBody({
  diff,
  htmlChanged,
  from,
  to,
  mode,
  onViewHtml,
}: {
  diff: DocumentDiff;
  htmlChanged: boolean | "failed" | null;
  from: number;
  to: number;
  mode: CompareMode;
  onViewHtml: () => void;
}) {
  const { t } = useTranslation("documents");
  const rows = renderableRows(diff.hunks);
  if (diff.too_large || rows === null) {
    return (
      <div className={styles.notice} data-testid="review-too-large">
        <p className={styles.noticeTitle}>{t("review.too_large_title")}</p>
        <p>{t("review.too_large_body", { added: diff.stats.added, removed: diff.stats.removed })}</p>
      </div>
    );
  }
  if (rows === 0) {
    if (mode === "text" && htmlChanged === null) return <LoadingLabel label={t("review.diff_loading")} />;
    if (mode === "text" && htmlChanged === "failed") {
      return (
        <div className={styles.notice} data-testid="review-html-check-failed" role="alert">
          <p>{t("review.html_check_failed", { from, to })}</p>
        </div>
      );
    }
    if (mode === "text" && htmlChanged) {
      return (
        <div className={styles.notice} data-testid="review-text-unchanged">
          <p>{t("review.no_text_change", { from, to })}</p>
          <Button size="sm" onClick={onViewHtml}>
            {t("review.view_in_html")}
          </Button>
        </div>
      );
    }
    return (
      <div className={styles.notice} data-testid="review-identical">
        <p>{t("review.identical", { from, to })}</p>
      </div>
    );
  }
  return <DiffLines hunks={diff.hunks} oldLines={diff.old_lines} newLines={diff.new_lines} />;
}
