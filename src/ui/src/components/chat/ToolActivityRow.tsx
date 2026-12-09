import { parseToolInput } from "../../utils/toolInput";
import {
  memo,
  useCallback,
  useEffect,
  useMemo,
  useReducer,
  type MouseEvent,
} from "react";
import { Icon } from "../ui";
import type { ToolActivity } from "../../stores/useAppStore";
import { useAppStore } from "../../stores/useAppStore";
import { relativizePath } from "../../hooks/toolSummary";
import { getCachedHighlight, highlightCode } from "../../utils/highlight";
import { HighlightedPlainText } from "./HighlightedPlainText";
import styles from "./ChatPanel.module.css";
import groupStyles from "./ToolCallGroup.module.css";
import { AgentStatus } from "../ui/AgentStatus";
import type { AgentStatusState } from "../../utils/agentStatusState";
import { toolCallReadLines } from "./toolCallRowMeta";
import { useTranslation } from "react-i18next";
import { toolGlyphName } from "./toolGlyph";
import { CodeBlock } from "./CodeBlock";
import { InlineEditSummary } from "./EditChangeSummary";
import {
  patchTextFromToolInput,
  summarizeToolActivityEdit,
} from "./editActivitySummary";
import { resolveToolSummary } from "./toolMetadata";
import { activitySummaryText } from "./agentToolCallRendering";
import {
  isAdvisorActivity,
  isSkillActivity,
  skillActivationName,
} from "./toolActivityGroups";
import { AdvisorBlock } from "./AdvisorBlock";
import { parseMcpToolName } from "./mcpToolName";
import { tryOpenAgentFileTab } from "../../utils/agentFiles";
import type { DiffLayer } from "../../types/diff";
import { parseAskUserQuestion } from "../../hooks/parseAgentQuestion";
import { DocumentToolCard } from "./documents/DocumentToolCard";
import { isDocCardActivity } from "./documents/docToolCall";
import { docCardModel } from "./documents/docCardModel";
import { documentRowSummary } from "./documents/docRowSummary";

interface ToolActivityRowProps {
  activity: ToolActivity;
  searchQuery: string;
  worktreePath?: string | null;
  /** Inline tool-display mode: drop the boxed chrome (border / outer
   *  margin / generous padding) so the row sits flush like its
   *  neighbours. Only consumed by the skill marker — generic tool rows
   *  pick up the compact treatment from a `.inlineTurnActivities`
   *  ancestor instead. */
  inline?: boolean;
  /** Set when the row is rendered inside an MCP group container (whose
   *  header already shows the server name): drop the redundant
   *  `mcp__<server>__` prefix and display the bare tool name. */
  mcp?: boolean;
  /** Set for rows of a grouped tool-call block: renders the row flat with
   *  a meta column (Read line count) and this status glyph at its end. */
  status?: AgentStatusState;
  /** The row belongs to the running turn. Only the advisor marker reads
   *  it: a consultation with no result is in progress while the turn runs,
   *  and was cut off once the turn has ended. */
  live?: boolean;
  /** The chat session the row belongs to (document cards act on it). */
  sessionId?: string;
}

interface ToolDetails {
  content: string;
  lang: string | null;
}

// Memoized: completed turns re-render with the transcript, and a row's props
// only change when its own activity object does.
export const ToolActivityRow = memo(function ToolActivityRow(
  props: ToolActivityRowProps,
) {
  // Skill invocations get a distinct, non-expandable presentation — a
  // "Loaded skill <skill>" marker with the skill glyph — instead of the
  // generic tool row, so a glance at the transcript shows which skills
  // the agent pulled in. Dispatched here (rather than an early return
  // inside the body) so the generic row's hooks stay unconditional.
  if (isSkillActivity(props.activity)) {
    return (
      <SkillActivationRow
        activity={props.activity}
        searchQuery={props.searchQuery}
        inline={props.inline}
      />
    );
  }
  if (isAdvisorActivity(props.activity)) {
    return (
      <AdvisorBlock
        activity={props.activity}
        searchQuery={props.searchQuery}
        inline={props.inline}
        live={props.live}
      />
    );
  }
  // A document call whose result is not the documented shape (or that has
  // none once the turn ended) falls through to the ordinary row.
  if (isDocCardActivity(props.activity) && docCardModel(props.activity, !!props.live)) {
    return <DocumentToolCard {...props} />;
  }
  return <GenericToolActivityRow {...props} />;
});

function SkillActivationRow({
  activity,
  searchQuery,
  inline,
}: {
  activity: ToolActivity;
  searchQuery: string;
  inline?: boolean;
}) {
  const { t } = useTranslation("chat");
  const skillName = skillActivationName(activity);
  return (
    <div
      className={inline ? `${styles.skillBlock} ${styles.skillBlockInline}` : styles.skillBlock}
    >
      <div
        className={
          inline
            ? `${styles.skillActivation} ${styles.skillActivationInline}`
            : styles.skillActivation
        }
      >
        <Icon name="skill"
          size={14}
          aria-hidden="true"
          className={styles.skillActivationIcon}
        />
        <span className={styles.skillActivationSuffix}>{t("skill_loaded")}</span>
        <span className={styles.skillActivationName}>
          <HighlightedPlainText text={skillName} query={searchQuery} />
        </span>
      </div>
    </div>
  );
}

function GenericToolActivityRow({
  activity,
  searchQuery,
  worktreePath,
  mcp,
  status,
}: ToolActivityRowProps) {
  const { t } = useTranslation("chat");
  const expanded = useAppStore((s) => !!s.expandedToolUseIds[activity.toolUseId]);
  const toggleToolUseExpanded = useAppStore((s) => s.toggleToolUseExpanded);
  const extendedToolCallOutput = useAppStore((s) => s.extendedToolCallOutput);
  // Derived from the input JSON only; memoized so a re-render (search
  // keystroke, transcript update) doesn't re-parse it.
  const editSummary = useMemo(
    () => summarizeToolActivityEdit(activity),
    // eslint-disable-next-line react-hooks/exhaustive-deps -- keyed on the fields it reads
    [activity.toolName, activity.inputJson],
  );
  const summary = documentRowSummary(activity) ?? activitySummaryText(activity);
  const readLines = status ? toolCallReadLines(activity) : null;
  // Inside an MCP container the server is already in the group header, so
  // show just the bare tool name (`search_datadog_dashboards`) instead of
  // the full `mcp__datadog__search_datadog_dashboards`.
  const displayName = mcp
    ? (parseMcpToolName(activity.toolName)?.tool ?? activity.toolName)
    : activity.toolName;
  const details = useMemo(() => toolDetails(activity), [activity]);
  const cachedHtml = details.lang
    ? getCachedHighlight(details.content, details.lang)
    : null;
  const [, forceUpdate] = useReducer((n: number) => n + 1, 0);

  useEffect(() => {
    if (!extendedToolCallOutput || !expanded || !details.lang || cachedHtml != null) {
      return;
    }
    let cancelled = false;
    void highlightCode(details.content, details.lang).then((html) => {
      if (!cancelled && html != null) forceUpdate();
    });
    return () => {
      cancelled = true;
    };
  }, [cachedHtml, details.content, details.lang, expanded, extendedToolCallOutput]);

  // Diff state is read at click time rather than subscribed to: every row in
  // every completed turn used to re-render on each diff refresh just to
  // keep this handler's closure current.
  const openEditedFile = useCallback(
    (filePath: string) => {
      const {
        selectedWorkspaceId,
        diffFiles,
        diffStagedFiles,
        openDiffTab,
        openFileTab,
        setDiffSelectedCommitHash,
      } = useAppStore.getState();
      if (!selectedWorkspaceId) return;
      // Agent-managed files (plans, memory) live outside the worktree, so
      // they have no diff entry and no worktree-relative form — route them
      // straight to a read-only Monaco tab.
      if (tryOpenAgentFileTab(selectedWorkspaceId, filePath, openFileTab)) return;
      const relativePath = relativizePath(filePath, worktreePath).replace(/\\/g, "/");
      const diffTarget = findDiffTarget(relativePath, diffFiles, diffStagedFiles);
      if (diffTarget) {
        openDiffTab(selectedWorkspaceId, diffTarget.path, diffTarget.layer);
        setDiffSelectedCommitHash(null);
        return;
      }
      openFileTab(selectedWorkspaceId, relativePath);
    },
    [worktreePath],
  );

  // The visible row shows the stripped `displayName`, but the toggle's
  // accessible label keeps the full `activity.toolName` (incl. the
  // `mcp__<server>__` prefix) so screen-reader users get an unambiguous,
  // server-qualified name — two servers can each expose a `query` tool.
  const label = `${expanded ? "Collapse" : "Expand"} ${activity.toolName} input details`;

  return (
    <div
      key={activity.toolUseId}
      className={status ? `${styles.toolActivity} ${groupStyles.row}` : styles.toolActivity}
    >
      <div
        className={status ? `${styles.toolHeader} ${groupStyles.rowHeader}` : styles.toolHeader}
      >
        {extendedToolCallOutput && (
          <button
            type="button"
            role="button"
            className={`${styles.toolDetailsToggle} ${
              expanded ? styles.toolDetailsToggleExpanded : ""
            }`}
            aria-expanded={expanded}
            aria-label={label}
            onClick={(event) => {
              event.stopPropagation();
              toggleToolUseExpanded(activity.toolUseId);
            }}
          >
            <Icon name="chevron-right" size={14} aria-hidden="true" />
          </button>
        )}
        {/* Inside an MCP group the header already carries the connector,
            and an edit summary draws its own pencil. */}
        {!mcp && !editSummary && (
          <Icon
            name={toolGlyphName(activity.toolName)}
            size={14}
            aria-hidden="true"
            className={styles.toolGlyph}
          />
        )}
        {editSummary ? (
          <InlineEditSummary
            summary={editSummary}
            searchQuery={searchQuery}
            worktreePath={worktreePath}
            onOpenFile={openEditedFile}
          />
        ) : (
          <span className={styles.toolName}>{displayName}</span>
        )}
        {!editSummary && summary && (
          <span className={styles.toolSummary}>
            <HighlightedPlainText
              text={relativizePath(summary, worktreePath)}
              query={searchQuery}
            />
          </span>
        )}
        {status && (
          <span className={groupStyles.rowEnd}>
            {readLines != null && (
              <span className={groupStyles.rowMeta}>
                {t("tool_meta_lines", { count: readLines })}
              </span>
            )}
            <AgentStatus state={status} decorative={false} />
          </span>
        )}
      </div>
      {extendedToolCallOutput && expanded && (
        <CodeBlock
          className={styles.toolDetailsCode}
          onClick={(event: MouseEvent<HTMLPreElement>) => event.stopPropagation()}
        >
          {details.lang && cachedHtml != null ? (
            <code
              className={`language-${details.lang}`}
              dangerouslySetInnerHTML={{ __html: cachedHtml }}
            />
          ) : (
            <code className={details.lang ? `language-${details.lang}` : undefined}>
              {details.content}
            </code>
          )}
        </CodeBlock>
      )}
    </div>
  );
}

function findDiffTarget(
  path: string,
  diffFiles: ReturnType<typeof useAppStore.getState>["diffFiles"],
  diffStagedFiles: ReturnType<typeof useAppStore.getState>["diffStagedFiles"],
): { path: string; layer: DiffLayer | null } | null {
  if (diffStagedFiles) {
    const layered: Array<[DiffLayer, typeof diffFiles]> = [
      ["unstaged", diffStagedFiles.unstaged],
      ["staged", diffStagedFiles.staged],
      ["untracked", diffStagedFiles.untracked],
      ["committed", diffStagedFiles.committed],
    ];
    for (const [layer, files] of layered) {
      const file = files.find((item) => item.path === path);
      if (file) return { path: file.path, layer };
    }
  }
  const file = diffFiles.find((item) => item.path === path);
  return file ? { path: file.path, layer: null } : null;
}

function toolDetails(activity: ToolActivity): ToolDetails {
  const input = parseToolInput(activity.inputJson);
  const display = resolveToolSummary(activity.toolName, activity.inputJson);
  const readableInput = input ? readableToolInput(activity.toolName, input) : null;

  if (readableInput) return readableInput;

  if (input && shouldShowStructuredInput(input, display.lang)) {
    return { content: JSON.stringify(input, null, 2), lang: "json" };
  }

  if (display.fullContent) {
    return { content: display.fullContent, lang: display.lang };
  }

  if (input) {
    return { content: JSON.stringify(input, null, 2), lang: "json" };
  }

  return { content: activity.inputJson || "{}", lang: null };
}



function shouldShowStructuredInput(
  input: Record<string, unknown>,
  summaryLang: string | null,
): boolean {
  if (summaryLang) return false;
  return Object.keys(input).length > 1;
}

function readableToolInput(
  toolName: string,
  input: Record<string, unknown>,
): ToolDetails | null {
  const normalized = toolName.toLowerCase();

  if (normalized === "askuserquestion") {
    const questions = parseAskUserQuestion(input);
    if (questions.length > 0) {
      const lines = ["questions:"];
      for (const q of questions) {
        lines.push(`  - question: ${yamlScalar(q.question)}`);
        if (q.header) lines.push(`    header: ${yamlScalar(q.header)}`);
        if (q.multiSelect) lines.push("    multiSelect: true");
        if (q.options.length > 0) {
          lines.push("    options:");
          for (const option of q.options) {
            lines.push(`      - label: ${yamlScalar(option.label)}`);
            if (option.description) {
              lines.push(
                `        description: ${yamlScalar(option.description)}`,
              );
            }
          }
        }
      }
      return { content: lines.join("\n"), lang: "yaml" };
    }
  }

  if (normalized === "edit") {
    const details = replacementDetails(input, {
      pathFields: ["file_path"],
      oldFields: ["old_string"],
      newFields: ["new_string"],
      oldLabel: "old_string",
      newLabel: "new_string",
    });
    if (details) return details;
  }

  if (normalized === "multiedit") {
    const filePath = stringField(input, "file_path");
    const edits = Array.isArray(input.edits) ? input.edits : [];
    if (filePath && edits.length > 0) {
      const lines = [`file_path: ${yamlScalar(filePath)}`, "edits:"];
      edits.forEach((edit, index) => {
        const record = recordFromUnknown(edit);
        if (!record) return;
        const oldString = stringField(record, "old_string");
        const newString = stringField(record, "new_string");
        lines.push(`  - index: ${index + 1}`);
        if (oldString !== null) appendBlock(lines, "    ", "old_string", oldString);
        if (newString !== null) appendBlock(lines, "    ", "new_string", newString);
      });
      return { content: lines.join("\n"), lang: "yaml" };
    }
  }

  if (normalized === "write") {
    const filePath = stringField(input, "file_path");
    const content = stringField(input, "content");
    if (filePath && content !== null) {
      const lines = [`file_path: ${yamlScalar(filePath)}`];
      appendBlock(lines, "", "content", content);
      return { content: lines.join("\n"), lang: "yaml" };
    }
  }

  if (normalized === "notebookedit") {
    const details = replacementDetails(input, {
      pathFields: ["notebook_path"],
      oldFields: ["old_source", "source"],
      newFields: ["new_source"],
      oldLabel: "old_source",
      newLabel: "new_source",
    });
    if (details) return details;
  }

  if (normalized.includes("str_replace")) {
    const details = replacementDetails(input, {
      pathFields: ["path", "file_path"],
      oldFields: ["old_str", "old_string"],
      newFields: ["new_str", "new_string"],
      oldLabel: "old_str",
      newLabel: "new_str",
    });
    if (details) return details;
  }

  const patch = patchTextFromToolInput(input);
  if (patch) return { content: patch, lang: "diff" };

  return null;
}

function replacementDetails(
  input: Record<string, unknown>,
  options: {
    pathFields: readonly string[];
    oldFields: readonly string[];
    newFields: readonly string[];
    oldLabel: string;
    newLabel: string;
  },
): ToolDetails | null {
  const filePath = firstStringField(input, options.pathFields);
  const oldString = firstStringField(input, options.oldFields);
  const newString = firstStringField(input, options.newFields);
  if (!filePath || (oldString === null && newString === null)) return null;

  const lines = [`file_path: ${yamlScalar(filePath)}`];
  if (oldString !== null) appendBlock(lines, "", options.oldLabel, oldString);
  if (newString !== null) appendBlock(lines, "", options.newLabel, newString);
  return { content: lines.join("\n"), lang: "yaml" };
}

function appendBlock(
  lines: string[],
  indent: string,
  label: string,
  value: string,
): void {
  lines.push(`${indent}${label}: |-`);
  if (value.length === 0) return;
  for (const line of value.split("\n")) {
    lines.push(`${indent}  ${line}`);
  }
}

function firstStringField(
  input: Record<string, unknown>,
  fields: readonly string[],
): string | null {
  for (const field of fields) {
    const value = stringField(input, field);
    if (value !== null) return value;
  }
  return null;
}

function stringField(input: Record<string, unknown>, field: string): string | null {
  const value = input[field];
  return typeof value === "string" ? value : null;
}

function recordFromUnknown(value: unknown): Record<string, unknown> | null {
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  return value as Record<string, unknown>;
}

function yamlScalar(value: string): string {
  return JSON.stringify(value);
}
