import { useTranslation } from "react-i18next";
import type { DiffHunk } from "../../client";
import { cx } from "../../design/cx";
import { lineSign } from "./format";
import styles from "./Changes.module.css";

/** One hunk, unified: a gutter of line numbers, the sign, and text that wraps in its own column. */
export function HunkView({ hunk }: { hunk: DiffHunk }) {
  const { t } = useTranslation("changes");
  return (
    <>
      <p className={styles.hunkHeader}>{hunk.header}</p>
      <ol className={styles.diff} aria-label={t("hunk_lines")}>
        {hunk.lines.map((line, i) => (
          <li
            key={i}
            className={cx(styles.line, line.line_type === "Added" && styles.lineAdded, line.line_type === "Removed" && styles.lineRemoved)}
          >
            <span className={styles.gutter} aria-hidden="true">
              {line.new_line_number ?? line.old_line_number ?? ""}
            </span>
            <span className={styles.sign} aria-label={t(`sign_${line.line_type === "Added" ? "added" : line.line_type === "Removed" ? "removed" : "context"}`)}>
              {lineSign(line)}
            </span>
            <span className={styles.code}>{line.content}</span>
          </li>
        ))}
      </ol>
    </>
  );
}
