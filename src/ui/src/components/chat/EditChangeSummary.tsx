import { memo, useContext, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Icon } from "../ui";
import { relativizePath } from "../../hooks/toolSummary";
import { bootstrapGrammarRegistry } from "../../utils/grammarRegistry";
import { getCachedHighlight, highlightCode } from "../../utils/highlight";
import { languageForFile } from "../../utils/languageForFile";
import { HighlightedPlainText } from "./HighlightedPlainText";
import type { EditFileStat, EditPreviewLine, EditSummary } from "./editActivitySummary";
import { ScrollContext } from "./ScrollContext";
import { MINUS } from "../../utils/format";
import styles from "./ChatPanel.module.css";

type PreviewState =
  | { status: "idle"; lines: EditPreviewLine[] }
  | { status: "loading"; lines: EditPreviewLine[] }
  | { status: "ready"; lines: EditPreviewLine[] }
  | { status: "error"; lines: EditPreviewLine[] };

export function InlineEditSummary({
  summary,
  searchQuery,
  worktreePath,
  onOpenFile,
}: {
  summary: EditSummary;
  searchQuery: string;
  worktreePath?: string | null;
  onOpenFile?: (filePath: string) => void;
}) {
  const { t } = useTranslation("chat");
  const file = summary.files[0];
  if (!file) return null;
  // Single-file is the common case (one Edit / Write call). Multi-file
  // happens when a tool (e.g. apply_patch / `diff --git` blob) touches
  // several files in one shot — render an "Editing N files" label so
  // the +/- totals match the surface, instead of misattributing the
  // aggregate churn to just `files[0]`.
  const isMulti = summary.files.length > 1;
  const relativePath = relativizePath(file.filePath, worktreePath);
  const pathContent = (
    <HighlightedPlainText
      text={relativePath}
      query={searchQuery}
    />
  );
  return (
    <span className={styles.inlineEditSummary}>
      <Icon name="edit" size={14} aria-hidden="true" className={styles.inlineEditIcon} />
      <span className={styles.inlineEditVerb}>{t("edit_summary_editing")}</span>
      {isMulti || !onOpenFile ? (
        <span className={styles.inlineEditPath}>
          {isMulti ? t("edit_summary_files", { count: summary.files.length }) : pathContent}
        </span>
      ) : (
        <button
          type="button"
          className={`${styles.inlineEditPath} ${styles.inlineEditPathButton} cc-file-path-link`}
          title={relativePath}
          onClick={(event) => {
            event.stopPropagation();
            onOpenFile(file.filePath);
          }}
        >
          {pathContent}
        </button>
      )}
      <ChangeStats added={summary.added} removed={summary.removed} />
    </span>
  );
}

export function TurnEditSummaryCard({
  summary,
  searchQuery,
  worktreePath,
  onLoadPreview,
  onOpenFile,
}: {
  summary: EditSummary;
  searchQuery: string;
  worktreePath?: string | null;
  onLoadPreview?: (filePath: string) => Promise<EditPreviewLine[]>;
  /** Open the file in the Monaco editor tab. Wired from
   *  `MessagesWithTurns` to `openFileTab(workspaceId, ...)` — same
   *  action the FILES tree uses, not the diff viewer. Undefined
   *  hides the popout button (e.g. when no workspace context is
   *  available). */
  onOpenFile?: (filePath: string) => void;
}) {
  const { t } = useTranslation("chat");
  const [listExpanded, setListExpanded] = useState(false);
  const [expandedFile, setExpandedFile] = useState<string | null>(null);
  const [previewByFile, setPreviewByFile] = useState<Record<string, PreviewState>>({});
  const [cacheVersion, setCacheVersion] = useState(0);
  // Plugin grammars register at startup; re-render once they're ready so
  // `languageForFile` resolves plugin-contributed extensions correctly.
  // Mirrors the same pattern used in DiffViewer.tsx.
  const [grammarsReady, setGrammarsReady] = useState(false);
  useEffect(() => {
    let cancelled = false;
    void bootstrapGrammarRegistry().then(() => {
      if (!cancelled) setGrammarsReady(true);
    });
    return () => { cancelled = true; };
  }, []);
  // In-flight tracker so rapid clicks before state commits can't fan
  // out duplicate `onLoadPreview` calls. A ref (not state) so the
  // check is synchronous — React Strict-Mode-safe and not re-run by
  // a state-updater double-invoke.
  const inFlightRef = useRef<Set<string>>(new Set());
  const { suppressNextAutoScrollRef } = useContext(ScrollContext);

  // Prewarm the Shiki line cache whenever the expanded file's preview lines
  // are available. Mirrors the same pattern used in DiffViewer.tsx: fire
  // async highlightCode per distinct line, then bump cacheVersion so the
  // memoized DiffPreviewLine instances re-evaluate getCachedHighlight.
  useEffect(() => {
    if (!expandedFile) return;
    const lang = languageForFile(expandedFile);
    if (!lang) return;
    const fileStat = summary.files.find((f) => f.filePath === expandedFile);
    if (!fileStat) return;
    const previewState = previewByFile[expandedFile];
    const lines =
      fileStat.previewLines.length > 0
        ? fileStat.previewLines
        : (previewState?.lines ?? []);
    const codeLines = lines.filter((l) => l.type !== "hunk").map((l) => l.content);
    if (codeLines.length === 0) return;
    let cancelled = false;
    void Promise.all(
      Array.from(new Set(codeLines)).map((code) => highlightCode(code, lang)),
    ).then(() => {
      if (!cancelled) setCacheVersion((v) => v + 1);
    });
    return () => {
      cancelled = true;
    };
  // grammarsReady isn't used directly but its presence in the dep array
  // causes the prewarm to re-run once plugin grammars finish loading.
   
  }, [expandedFile, previewByFile, summary.files, grammarsReady]);

  const toggleFile = (file: EditFileStat) => {
    const isOpening = expandedFile !== file.filePath;
    if (isOpening) {
      // Prevent useStickyScroll from auto-scrolling to bottom when the preview
      // appears — that scroll fires before the browser paints, causing a
      // visible upward flash before any post-hoc correction could run.
      suppressNextAutoScrollRef.current = true;
    }
    setExpandedFile((current) => (current === file.filePath ? null : file.filePath));

    if (file.previewLines.length > 0 || !onLoadPreview) return;
    // Skip ONLY for `loading`/`ready`. An `error` entry must still
    // permit a retry on the next click — the previous gate
    // (`previewByFile[file.filePath]` truthy) permanently locked an
    // error out, so a transient backend failure was unrecoverable
    // without a remount.
    const existing = previewByFile[file.filePath];
    if (existing && (existing.status === "loading" || existing.status === "ready")) {
      return;
    }
    if (inFlightRef.current.has(file.filePath)) return;
    inFlightRef.current.add(file.filePath);
    setPreviewByFile((current) => ({
      ...current,
      [file.filePath]: { status: "loading", lines: [] },
    }));
    onLoadPreview(file.filePath)
      .then((lines) => {
        setPreviewByFile((current) => ({
          ...current,
          [file.filePath]: { status: "ready", lines },
        }));
      })
      .catch(() => {
        setPreviewByFile((current) => ({
          ...current,
          [file.filePath]: { status: "error", lines: [] },
        }));
      })
      .finally(() => {
        inFlightRef.current.delete(file.filePath);
      });
  };

  return (
    <div className={styles.turnEditSummary}>
      <button
        type="button"
        className={styles.turnEditSummaryHeader}
        aria-expanded={listExpanded}
        onClick={() => setListExpanded((v) => !v)}
      >
        <span className={styles.turnEditSummaryTitle}>
          {t("edit_summary_files_changed", { count: summary.files.length })}
        </span>
        <ChangeStats added={summary.added} removed={summary.removed} />
        {listExpanded ? <Icon name="chevron-up" size={14} /> : <Icon name="chevron-down" size={14} />}
      </button>
      {listExpanded && <div className={styles.turnEditFileList}>
        {summary.files.map((file) => {
          const expanded = expandedFile === file.filePath;
          const previewState = previewByFile[file.filePath];
          const previewLines = file.previewLines.length > 0
            ? file.previewLines
            : previewState?.lines ?? [];
          const canExpand = file.previewLines.length > 0 || !!onLoadPreview;
          const language = languageForFile(file.filePath);
          return (
            <div
              key={file.filePath}
              className={styles.turnEditFile}
            >
              <div className={styles.turnEditFileRowWrap}>
                <button
                  type="button"
                  className={styles.turnEditFileRow}
                  aria-expanded={expanded}
                  disabled={!canExpand}
                  onClick={() => toggleFile(file)}
                >
                  <span className={styles.turnEditFilePath}>
                    <HighlightedPlainText
                      text={relativizePath(file.filePath, worktreePath)}
                      query={searchQuery}
                    />
                  </span>
                  <ChangeStats added={file.added} removed={file.removed} />
                </button>
                {/* Action cluster: popout (open file in Monaco
                 * editor) + chevron (expand inline preview). Kept as
                 * siblings of the row button so the popout click
                 * doesn't toggle expansion — distinct intents,
                 * distinct buttons. Mirrors the Codex / GitHub PR
                 * file-row affordance. */}
                <div className={styles.turnEditFileActions}>
                  {onOpenFile && (
                    <button
                      type="button"
                      className={styles.turnEditFileActionBtn}
                      title={t("edit_summary_open_in_editor")}
                      aria-label={t("edit_summary_open_in_editor_aria", { path: file.filePath })}
                      onClick={(e) => {
                        e.stopPropagation();
                        onOpenFile(file.filePath);
                      }}
                    >
                      <Icon name="file-edit" size={14} />
                    </button>
                  )}
                  {canExpand && (
                    <button
                      type="button"
                      className={styles.turnEditFileActionBtn}
                      aria-label={expanded ? t("edit_summary_collapse_preview") : t("edit_summary_expand_preview")}
                      aria-expanded={expanded}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleFile(file);
                      }}
                    >
                      {expanded ? <Icon name="chevron-up" size={14} /> : <Icon name="chevron-down" size={14} />}
                    </button>
                  )}
                </div>
              </div>
              {expanded && (
                <InlineDiffPreview
                  lines={previewLines}
                  status={previewState?.status ?? "ready"}
                  language={language}
                  cacheVersion={cacheVersion}
                />
              )}
            </div>
          );
        })}
      </div>}
    </div>
  );
}

function ChangeStats({ added, removed }: { added: number; removed: number }) {
  return (
    <span className={styles.changeStats}>
      <AnimatedStat value={added} prefix="+" className={styles.changeStatsAdded} />
      <AnimatedStat value={removed} prefix={MINUS} className={styles.changeStatsRemoved} />
    </span>
  );
}

function AnimatedStat({
  value,
  prefix,
  className,
}: {
  value: number;
  prefix: "+" | typeof MINUS;
  className: string;
}) {
  return (
    <span
      key={`${prefix}${value}`}
      className={`${styles.changeStatsValue} ${
        prefix === "+" ? styles.changeStatsValueUp : styles.changeStatsValueDown
      } ${className}`}
    >
      {prefix}
      {value}
    </span>
  );
}

function InlineDiffPreview({
  lines,
  status,
  language,
  cacheVersion,
}: {
  lines: EditPreviewLine[];
  status: PreviewState["status"];
  language: string | null;
  cacheVersion: number;
}) {
  const { t } = useTranslation("chat");
  if (status === "loading") {
    return <div className={styles.turnEditDiffState}>{t("edit_summary_loading_diff")}</div>;
  }
  if (status === "error") {
    return <div className={styles.turnEditDiffState}>{t("edit_summary_diff_unavailable")}</div>;
  }
  if (lines.length === 0) {
    return <div className={styles.turnEditDiffState}>{t("edit_summary_no_preview_lines")}</div>;
  }
  return (
    <div className={styles.turnEditDiffPreview}>
      {lines.map((line, index) => (
        <DiffPreviewLine
          key={`${index}:${line.type}`}
          line={line}
          language={language}
          cacheVersion={cacheVersion}
        />
      ))}
    </div>
  );
}

const DiffPreviewLine = memo(function DiffPreviewLine({
  line,
  language,
  cacheVersion: _cacheVersion,
}: {
  line: EditPreviewLine;
  language: string | null;
  // Passed solely to bust memo when the Shiki cache is primed — not
  // read directly. Same pattern as LineContent in DiffViewer.tsx.
  cacheVersion: number;
}) {
  // Hunk separators get their own full-width row (no gutters):
  // optional `@@ -X,Y +A,B @@` header text inline (workspace-diff
  // path) or just a divider band (activity path, where multiple Edit
  // calls merge into one file). Either way it visually breaks a
  // multi-region diff into chunks instead of one tall blob.
  if (line.type === "hunk") {
    return (
      <div className={styles.turnEditDiffHunk}>
        {line.content ? <code>{line.content}</code> : null}
      </div>
    );
  }
  const lineClass =
    line.type === "added"
      ? styles.turnEditDiffLineAdded
      : line.type === "removed"
        ? styles.turnEditDiffLineRemoved
        : "";
  const html = language ? getCachedHighlight(line.content, language) : null;
  return (
    <div className={`${styles.turnEditDiffLine} ${lineClass}`}>
      <span className={styles.turnEditDiffLineNumber}>
        {line.oldLineNumber ?? ""}
      </span>
      <span className={styles.turnEditDiffLineNumber}>
        {line.newLineNumber ?? ""}
      </span>
      <span className={styles.turnEditDiffPrefix}>
        {line.type === "added" ? "+" : line.type === "removed" ? "-" : " "}
      </span>
      {html !== null ? (
        <code
          className={styles.turnEditDiffContent}
          dangerouslySetInnerHTML={{ __html: html }}
        />
      ) : (
        <code className={styles.turnEditDiffContent}>{line.content || " "}</code>
      )}
    </div>
  );
});
