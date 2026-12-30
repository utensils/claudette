import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Button } from "../../ui";
import { formatTimeAgo } from "../../project/timeAgo";
import { harnessLabel } from "../library/libraryModel";
import type { DocumentVersion } from "../../../types/documents";
import { versionAuthor, type ReviewSelection } from "./reviewModel";
import styles from "./Review.module.css";

export interface HistoryRailProps {
  /** Newest first. */
  versions: readonly DocumentVersion[];
  current: number;
  selection: ReviewSelection;
  /** Show only this version (Enter, click). */
  onShow: (n: number) => void;
  /** Add or drop this version in the comparison (Space, Shift-click). */
  onToggleCompare: (n: number) => void;
  /** The version Restore would copy, or `null` for the current version. */
  restoreFrom: number | null;
  restoring: boolean;
  onRestore: () => void;
}

/** The History tab: every version, newest first, and Restore. A listbox: arrows move focus, Enter
 *  shows a version, Space (or Shift/Ctrl/Cmd-click) picks a second one to
 *  compare. Everything read from a version (summary, names) is text. */
export function HistoryRail({
  versions,
  current,
  selection,
  onShow,
  onToggleCompare,
  restoreFrom,
  restoring,
  onRestore,
}: HistoryRailProps) {
  const { t } = useTranslation("documents");
  const keysId = useId();
  const itemRefs = useRef<(HTMLLIElement | null)[]>([]);
  const [focusIndex, setFocusIndex] = useState<number | null>(null);
  // The tab stop is the selected version (the newest only when it is), until
  // the user moves focus inside the rail.
  const selectedIndex = Math.max(0, versions.findIndex((v) => v.number === selection.to));
  const active = Math.min(focusIndex ?? selectedIndex, Math.max(0, versions.length - 1));

  // A version chosen elsewhere (the header menu) moves the tab stop to it.
  const listRef = useRef<HTMLUListElement>(null);
  useEffect(() => {
    if (!listRef.current?.contains(document.activeElement)) setFocusIndex(null);
  }, [selection.to]);

  const isSelected = (n: number) => n === selection.to || n === selection.from;

  const move = (index: number) => {
    setFocusIndex(index);
    itemRefs.current[index]?.focus();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLLIElement>, index: number, n: number) => {
    if (e.altKey || e.metaKey || e.ctrlKey) return;
    switch (e.key) {
      case "ArrowDown":
        e.preventDefault();
        move(Math.min(versions.length - 1, index + 1));
        break;
      case "ArrowUp":
        e.preventDefault();
        move(Math.max(0, index - 1));
        break;
      case "Home":
        e.preventDefault();
        move(0);
        break;
      case "End":
        e.preventDefault();
        move(versions.length - 1);
        break;
      case "Enter":
        e.preventDefault();
        onShow(n);
        break;
      case " ":
        e.preventDefault();
        onToggleCompare(n);
        break;
    }
  };

  return (
    <div className={styles.rail}>
      <div className={styles.railHeader}>
        <span className={styles.railCount}>{t("review.versions", { count: versions.length })}</span>
        <span>{t("review.history_hint")}</span>
      </div>
      {/* Every key, for screen readers; the line above is the short form. */}
      <p id={keysId} className={styles.srOnly}>
        {t("review.rail_hint")}
      </p>
      <ul
        ref={listRef}
        className={styles.railList}
        role="listbox"
        aria-multiselectable="true"
        aria-label={t("review.rail_label")}
        aria-describedby={keysId}
        data-testid="review-rail"
      >
        {versions.map((v, index) => (
          <li
            key={v.number}
            ref={(el) => {
              itemRefs.current[index] = el;
            }}
            role="option"
            aria-selected={isSelected(v.number)}
            tabIndex={index === active ? 0 : -1}
            className={`${styles.railItem} ${isSelected(v.number) ? styles.railItemSelected : ""}`}
            data-version={v.number}
            onFocus={() => setFocusIndex(index)}
            onKeyDown={(e) => onKeyDown(e, index, v.number)}
            onClick={(e) => {
              if (e.shiftKey || e.ctrlKey || e.metaKey) onToggleCompare(v.number);
              else onShow(v.number);
            }}
          >
            <span className={styles.railTop}>
              <span className={styles.railNumber}>{t("review.version", { n: v.number })}</span>
              {v.number === current && (
                <span className={styles.badge}>{t("review.current_badge")}</span>
              )}
              {selection.from !== null && isSelected(v.number) && (
                <span className={styles.badge}>
                  {v.number === selection.from ? t("review.side_from", { n: v.number }) : t("review.side_to", { n: v.number })}
                </span>
              )}
            </span>
            <span className={styles.railSummary}>{summaryFor(v, t)}</span>
            <span className={styles.railMeta}>
              {authorLine(v, t)}
              <span aria-hidden="true"> · </span>
              {formatTimeAgo(v.created_at)}
            </span>
          </li>
        ))}
      </ul>
      <div className={styles.railFooter}>
        <Button size="sm" disabled={restoreFrom === null || restoring} onClick={onRestore}>
          {t("review.restore", { from: restoreFrom ?? selection.to, to: current + 1 })}
        </Button>
        <p className={styles.note}>
          {restoreFrom === null
            ? t("review.restore_is_current", { n: selection.to })
            : t("review.restore_note", { n: current })}
        </p>
      </div>
    </div>
  );
}

type T = TFunction<"documents">;

function summaryFor(v: DocumentVersion, t: T): string {
  // The core's own restore summary is English; label a restore from its data.
  if (v.source === "restore" && v.restored_from !== null) {
    return t("review.restored_from", { n: v.restored_from });
  }
  return v.change_summary?.trim() ? v.change_summary : t("review.no_summary");
}

function authorLine(v: DocumentVersion, t: T): string {
  const a = versionAuthor(v);
  if (a.who === "you") return t("review.you");
  const who = a.who === "cli" ? t("review.cli") : a.harness ? harnessLabel(a.harness) : "";
  return [who, a.workspace].filter((p): p is string => !!p).join(" · ");
}
