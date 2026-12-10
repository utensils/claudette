import { useState, type ReactNode } from "react";
import { LoadingLabelView } from "../ui/LoadingLabelView";
import { RichBlockError, RichBlockFrame } from "./RichBlockFrame";
import { codeText } from "./copyText";
import { useBlockHost, type CodeExcerpt, type ExcerptDiffLine, type ExcerptLine } from "./host";
import { useHostLoad } from "./useHostLoad";
import type { CodeSpec } from "./types";
import styles from "./CodeBlock.module.css";

const SHORT_SHA = 7;

interface RowData {
  key: string;
  n?: number;
  text: string;
  kind: "context" | "add" | "del";
}

function rowsOf(lines: ExcerptLine[], diff: ExcerptDiffLine[] | undefined): RowData[] {
  if (diff) {
    return diff.map((d, i) => ({
      key: `d${i}`,
      n: d.new_n,
      text: d.text,
      kind: d.kind === "remove" ? "del" : d.kind,
    }));
  }
  return lines.map((l) => ({ key: `l${l.n}`, n: l.n, text: l.text, kind: "context" }));
}

/**
 * Lines of a file at a commit, read through the host. The caption carries
 * path, short commit and range; the footer says whether the pinned lines
 * still match HEAD and opens the file in the editor. Long lines scroll
 * sideways rather than wrapping.
 */
export function CodeBlock({ spec, fallback }: { spec: CodeSpec; fallback: ReactNode }) {
  const { t, readCodeExcerpt, openFile } = useBlockHost();
  const [showHead, setShowHead] = useState(false);
  const excerpt = useHostLoad<CodeExcerpt>(
    spec.path,
    () => readCodeExcerpt({ path: spec.path, commit: spec.commit, from: spec.from, to: spec.to, diffFrom: spec.diffFrom }),
    [spec.path, spec.commit, spec.from, spec.to, spec.diffFrom, readCodeExcerpt],
  );
  if (excerpt.status === "error") {
    return <RichBlockError kind="code" error={excerpt.error} fallback={fallback} />;
  }
  if (excerpt.status === "loading") {
    return (
      <RichBlockFrame kind="code" caption={spec.path} fallback={fallback}>
        <LoadingLabelView label={t("rich_block_loading_source", { path: spec.path })} />
      </RichBlockFrame>
    );
  }
  const data = excerpt.value;
  const sha = data.commit.slice(0, SHORT_SHA);
  if (!data.exists_at_commit) {
    return (
      <RichBlockError
        kind="code"
        error={t("rich_block_code_missing", { path: spec.path, commit: sha })}
        fallback={fallback}
      />
    );
  }
  const current = showHead && data.head_lines ? data.head_lines : data.lines;
  const rows = rowsOf(current, showHead ? undefined : data.diff?.lines);
  const hl = spec.highlight;
  const canShowHead = data.changed_at_head && data.head_lines !== undefined;
  const last = data.lines.length > 0 ? data.lines[data.lines.length - 1].n : spec.to;
  const first = data.lines.length > 0 ? data.lines[0].n : spec.from;
  return (
    <RichBlockFrame
      kind="code"
      caption={
        <>
          <span className={styles.path}>{spec.path}</span>{" "}
          <span className={styles.meta}>
            {t("rich_block_code_range", { sha, from: first, to: last })}
          </span>
        </>
      }
      fallback={fallback}
      copyText={() => codeText(rows)}
      footer={
        <>
          <span>{t("rich_block_code_pinned", { sha })}</span>
          {/* No HEAD to compare with (a document, D11): claim nothing. */}
          {data.head_commit !== "" && <span aria-hidden="true">·</span>}
          {data.head_commit === "" ? null : !data.exists_at_head ? (
            <span>{t("rich_block_code_gone_at_head")}</span>
          ) : data.changed_at_head ? (
            <>
              <span>{t("rich_block_code_changed")}</span>
              {canShowHead && (
                <button
                  type="button"
                  className={styles.link}
                  aria-pressed={showHead}
                  onClick={() => setShowHead((v) => !v)}
                >
                  {showHead ? t("rich_block_code_show_pinned") : t("rich_block_code_show_current")}
                </button>
              )}
            </>
          ) : (
            <span>{t("rich_block_code_unchanged")}</span>
          )}
          {openFile && (
            <button
              type="button"
              className={`${styles.link} ${styles.open}`}
              onClick={() => openFile(spec.path, hl?.from ?? first)}
            >
              {t("rich_block_code_open")}
            </button>
          )}
        </>
      }
    >
      <div className={styles.scroll} tabIndex={0} role="region" aria-label={t("rich_block_code_region", { path: spec.path })}>
        <pre className={styles.code}>
          {rows.map((r) => {
            const highlighted = r.kind === "context" && r.n !== undefined && hl !== undefined && r.n >= hl.from && r.n <= hl.to;
            return (
              <span key={r.key} className={styles.line} data-kind={r.kind} data-highlight={highlighted || undefined}>
                <span className={styles.num} aria-hidden="true">
                  {r.kind === "add" ? "+" : r.kind === "del" ? "−" : r.n}
                </span>
                {r.text}
                {"\n"}
              </span>
            );
          })}
        </pre>
      </div>
    </RichBlockFrame>
  );
}
