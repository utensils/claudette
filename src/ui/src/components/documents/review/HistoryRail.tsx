import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { Icon } from "../../ui";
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
}

/** The version history, newest first. A listbox: arrows move focus, Enter
 *  shows a version, Space (or Shift/Ctrl/Cmd-click) picks a second one to
 *  compare. Everything read from a version (summary, names) is text. */
export function HistoryRail({
  versions,
  current,
  selection,
  onShow,
  onToggleCompare,
}: HistoryRailProps) {
  const { t } = useTranslation("documents");
  const itemRefs = useRef<(HTMLLIElement | null)[]>([]);
  const [focusIndex, setFocusIndex] = useState<number | null>(null);
  // The tab stop is the selected version (the newest only when it is), until
  // the user moves focus inside the rail.
  const selectedIndex = Math.max(0, versions.findIndex((v) => v.number === selection.to));
  const active = Math.min(focusIndex ?? selectedIndex, Math.max(0, versions.length - 1));

  // Entering the review puts focus on the selected version.
  const enteredAt = useRef(selectedIndex);
  useEffect(() => {
    itemRefs.current[enteredAt.current]?.focus();
  }, []);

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
    <aside className={styles.rail} aria-label={t("review.history")}>
      <div className={styles.railHeader}>
        <Icon name="history" size={14} />
        <h3 className={styles.railTitle}>{t("review.history")}</h3>
        <span className={styles.railCount}>{t("review.versions", { count: versions.length })}</span>
      </div>
      <ul
        className={styles.railList}
        role="listbox"
        aria-multiselectable="true"
        aria-label={t("review.rail_label")}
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
              <span className={styles.railSummary}>{summaryFor(v, t)}</span>
              {v.number === current && (
                <span className={styles.badge}>{t("review.current_badge")}</span>
              )}
              {selection.from !== null && isSelected(v.number) && (
                <span className={styles.badge}>
                  {v.number === selection.from ? t("review.side_from", { n: v.number }) : t("review.side_to", { n: v.number })}
                </span>
              )}
            </span>
            <span className={styles.railMeta}>
              {authorLine(v, t)}
              <span aria-hidden="true"> · </span>
              {formatTimeAgo(v.created_at)}
            </span>
          </li>
        ))}
      </ul>
      <p className={styles.note}>{t("review.rail_hint")}</p>
    </aside>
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
