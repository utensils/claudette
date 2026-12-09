import { memo, useId, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import type { ToolActivity } from "../../stores/useAppStore";
import { relativizePath } from "../../hooks/toolSummary";
import { useNow } from "../../hooks/useNow";
import { HighlightedPlainText } from "./HighlightedPlainText";
import styles from "./ChatPanel.module.css";
import rowStyles from "./SubagentRow.module.css";
import { formatDurationMs } from "./chatHelpers";
import { formatTokens } from "./formatTokens";
import { agentPromptText, agentToolCallSummary } from "./agentToolCallRendering";
import { DisclosureHeader } from "./DisclosureHeader";
import { InlineEditSummary } from "./EditChangeSummary";
import { summarizeAgentToolCallEdit } from "./editActivitySummary";
import { TaskStateIcon } from "./TaskStateIcon";
import { toolGlyphName } from "./toolGlyph";
import { Icon } from "../ui";
import { ThinkingBlock } from "./ThinkingBlock";
import { HighlightedMessageMarkdown } from "./HighlightedMessageMarkdown";
import { deriveSubagentRow, type SubagentRow } from "./subagentRowModel";
import {
  agentResultText,
  agentTaskState,
  isAgentRunningState,
  withHostAgentStatus,
} from "./agentActivityDisplay";
import { useHostAgentStatuses } from "../../hooks/useHostAgentStatus";
import { SubagentModelChip } from "./SubagentModelChip";
import { StopAgentsButton } from "./StopAgentButton";
import { AgentRecencyLabel, ToolCallSparkline } from "./SubagentRowParts";
import { agentActionText } from "../../utils/agentLatestAction";
import { agentRecency } from "../../utils/agentSilence";

/** Nested tool calls shown before the "show all" affordance. Long-running
 *  subagents routinely make 50–200 calls; rendering every row buries the
 *  prompt and result the user actually came for. The *latest* calls are
 *  kept because they are what a live reader is watching. */
export const AGENT_VISIBLE_CALLS = 8;

/** Results longer than this start clamped behind a "show full result"
 *  toggle so a single verbose subagent doesn't dominate the transcript. */
const AGENT_RESULT_CLAMP_CHARS = 1200;

export const AgentToolCallGroup = memo(function AgentToolCallGroup({
  activity: savedActivity,
  sessionId,
  searchQuery,
  worktreePath,
  inline = false,
  collapsed,
  onToggle,
  live = false,
}: {
  activity: ToolActivity;
  /** Owning chat session, used to scope host-status lookups and stop a
   *  running background agent directly from its row. */
  sessionId?: string;
  searchQuery: string;
  worktreePath?: string | null;
  inline?: boolean;
  /**
   * Optional collapse state. When `onToggle` is provided alongside this,
   * the row becomes interactive (chevron + click/keyboard) and the details
   * are hidden while `collapsed` is true. The row itself (title, model,
   * latest action, counts) stays visible regardless: Agent invocations run
   * for minutes and a fully-hidden live agent would feel dead. The `inline`
   * mode (grouped-tool-calls setting OFF) ignores both props to preserve
   * the original always-expanded behavior.
   */
  collapsed?: boolean;
  onToggle?: () => void;
  /** The enclosing turn is still running — an Agent with no reported
   *  status yet reads as in-progress rather than unknown. */
  live?: boolean;
}) {
  const { t } = useTranslation("chat");
  const [hostStatus] = useHostAgentStatuses([savedActivity.toolUseId], sessionId);
  const activity = useMemo(
    () => withHostAgentStatus(savedActivity, hostStatus),
    [savedActivity, hostStatus],
  );
  const [showAllCalls, setShowAllCalls] = useState(false);
  const [showFullResult, setShowFullResult] = useState(false);
  const nestedId = useId();

  const collapsible = !inline && typeof onToggle === "function";
  const isCollapsed = collapsible && collapsed === true;

  // Tick while the agent runs (elapsed, sparkline, relative call times).
  const now = useNow(isAgentRunningState(agentTaskState(activity, live)));
  const row = deriveSubagentRow(activity, { live, now, worktreePath });

  const prompt = agentPromptText(activity);
  const calls = activity.agentToolCalls ?? [];
  const thinkingBlocks = activity.agentThinkingBlocks ?? [];
  const resultText = agentResultText(activity);

  // A search query must be able to reach hidden calls and the clamped
  // tail of the result — otherwise the search bar counts hits the user
  // can't see.
  const searching = searchQuery.length > 0;
  const hiddenCallCount =
    showAllCalls || searching ? 0 : Math.max(0, calls.length - AGENT_VISIBLE_CALLS);
  const visibleCalls = hiddenCallCount > 0 ? calls.slice(hiddenCallCount) : calls;
  const resultClamped =
    !showFullResult && !searching && resultText.length > AGENT_RESULT_CLAMP_CHARS;

  const rowContent = (
    <SubagentRowSummary row={row} now={now} searchQuery={searchQuery} worktreePath={worktreePath} />
  );

  const canStop = row.running && !!sessionId && !!activity.agentTaskId;
  const headerEl = collapsible ? (
    <DisclosureHeader
      className={rowStyles.agentRowHeader}
      expanded={!isCollapsed}
      onToggle={onToggle}
      ariaLabel={
        isCollapsed
          ? t("agent_transcript_expand_aria", { tool: row.title })
          : t("agent_transcript_collapse_aria", { tool: row.title })
      }
      ariaControls={nestedId}
    >
      {rowContent}
    </DisclosureHeader>
  ) : (
    <div className={`${rowStyles.agentRowHeader} ${rowStyles.agentRowHeaderStatic}`}>
      {rowContent}
    </div>
  );

  return (
    <div
      className={inline ? styles.agentToolGroupInline : rowStyles.agentRow}
      data-state={row.state}
      data-agent-tool-use-id={activity.toolUseId}
    >
      {canStop ? (
        <div className={rowStyles.rowHeaderBar}>
          {headerEl}
          <div className={rowStyles.rowStopWrap}>
            <StopAgentsButton
              sessionId={sessionId}
              taskIds={[activity.agentTaskId!]}
              mode="single"
              agentTitle={row.title}
            />
          </div>
        </div>
      ) : (
        headerEl
      )}
      {!isCollapsed && (
        <div id={nestedId} className={`${styles.agentNestedChat} ${rowStyles.agentRowBody}`}>
          <SubagentFacts row={row} />
          {prompt && (
            <div className={styles.agentNestedMessage}>
              <div className={styles.agentNestedRole}>{t("agent_nested_prompt")}</div>
              <div className={styles.agentNestedText}>
                <HighlightedPlainText
                  text={relativizePath(prompt, worktreePath)}
                  query={searchQuery}
                />
              </div>
            </div>
          )}
          {thinkingBlocks.map((thinking, index) => (
            <ThinkingBlock
              key={`${activity.toolUseId}:thinking:${index}`}
              content={thinking}
              isStreaming={false}
              searchQuery={searchQuery}
            />
          ))}
          {calls.length > 0 && (
            <div className={styles.agentNestedSection}>
              <div className={styles.agentNestedRole}>
                {hiddenCallCount > 0
                  ? t("agent_latest_calls", { count: calls.length })
                  : t("agent_nested_tool_calls")}
              </div>
              <div className={styles.agentToolCallList}>
                {visibleCalls.map((call) => {
                  const callSummary = agentToolCallSummary(call);
                  const editSummary = summarizeAgentToolCallEdit(call);
                  // Relative call times only mean something while the agent
                  // is live; a replayed transcript would read "5137h".
                  const age = row.running
                    ? agentRecency(call.startedAt, now, false)
                    : null;
                  return (
                    <div key={call.toolUseId} className={styles.agentToolCall}>
                      {!editSummary && (
                        <Icon
                          name={toolGlyphName(call.toolName)}
                          size={14}
                          className={styles.toolGlyph}
                        />
                      )}
                      {editSummary ? (
                        <InlineEditSummary
                          summary={editSummary}
                          searchQuery={searchQuery}
                          worktreePath={worktreePath}
                        />
                      ) : (
                        <span className={styles.agentToolCallName}>{call.toolName}</span>
                      )}
                      {!editSummary && callSummary && (
                        <span className={styles.agentToolCallSummary}>
                          <HighlightedPlainText
                            text={relativizePath(callSummary, worktreePath)}
                            query={searchQuery}
                          />
                        </span>
                      )}
                      <TaskStateIcon
                        state={
                          call.status === "completed"
                            ? "done"
                            : call.status === "failed"
                              ? "error"
                              : "progress"
                        }
                        label={call.status}
                        className={styles.agentToolCallStateIcon}
                      />
                      {age && (
                        <AgentRecencyLabel
                          recency={age}
                          bare
                          className={rowStyles.callAge}
                          title={call.startedAt}
                        />
                      )}
                    </div>
                  );
                })}
                {hiddenCallCount > 0 && (
                  <button
                    type="button"
                    className={styles.agentShowMore}
                    onClick={() => setShowAllCalls(true)}
                  >
                    {t("agent_show_all_calls", { count: calls.length })}
                  </button>
                )}
                {showAllCalls && calls.length > AGENT_VISIBLE_CALLS && (
                  <button
                    type="button"
                    className={styles.agentShowMore}
                    onClick={() => setShowAllCalls(false)}
                  >
                    {t("agent_show_fewer_calls")}
                  </button>
                )}
              </div>
            </div>
          )}
          {resultText && (
            <div className={styles.agentNestedMessage}>
              <div className={styles.agentNestedRole}>{t("agent_nested_result")}</div>
              <div
                className={
                  resultClamped
                    ? `${styles.agentNestedMarkdown} ${styles.agentResultClamped}`
                    : styles.agentNestedMarkdown
                }
              >
                <HighlightedMessageMarkdown
                  content={resultText}
                  query={searchQuery}
                  collapsibleCodeBlocks
                />
              </div>
              {resultText.length > AGENT_RESULT_CLAMP_CHARS && !searching && (
                <button
                  type="button"
                  className={styles.agentShowMore}
                  onClick={() => setShowFullResult((v) => !v)}
                >
                  {showFullResult ? t("agent_result_show_less") : t("agent_result_show_more")}
                </button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
});

/** The two-line row: title and numbers, then model, type and the latest
 *  action (or, once finished, the first line of the result). */
function SubagentRowSummary({
  row,
  now,
  searchQuery,
  worktreePath,
}: {
  row: SubagentRow;
  now: number;
  searchQuery: string;
  worktreePath?: string | null;
}) {
  const { t } = useTranslation("chat");
  const recency = row.running ? agentRecency(row.lastEventAt, now, true) : null;
  const action = row.latest ? agentActionText(row.latest) : null;
  return (
    <>
      <TaskStateIcon state={row.state} className={rowStyles.rowGlyph} />
      <span className={rowStyles.rowTitle}>
        <HighlightedPlainText text={relativizePath(row.title, worktreePath)} query={searchQuery} />
      </span>
      <span className={rowStyles.rowStats}>
        {row.sparkline && <ToolCallSparkline counts={row.sparkline} />}
        {row.callCount !== null && <span>{t("agent_calls", { count: row.callCount })}</span>}
        {row.tokens !== null && (
          <span title={t("agent_tokens", { tokens: formatTokens(row.tokens) })}>
            {formatTokens(row.tokens)}
          </span>
        )}
        {row.elapsedMs !== null && row.elapsedMs > 0 && (
          <span className={rowStyles.rowElapsed}>{formatDurationMs(row.elapsedMs)}</span>
        )}
      </span>
      <span className={rowStyles.rowMeta}>
        {row.model && (
          <SubagentModelChip
            model={row.model}
            subagentType={row.subagentType}
            searchQuery={searchQuery}
          />
        )}
        {row.subagentType && (
          <span className={rowStyles.rowType}>
            <HighlightedPlainText text={row.subagentType} query={searchQuery} />
          </span>
        )}
        {(action || row.resultLine) && (row.model || row.subagentType) && (
          <span className={rowStyles.rowSep} aria-hidden="true">·</span>
        )}
        {action && (
          <span className={rowStyles.rowAction}>
            <HighlightedPlainText text={action} query={searchQuery} />
          </span>
        )}
        {!action && row.resultLine && (
          <span className={rowStyles.rowResult}>
            <HighlightedPlainText text={row.resultLine} query={searchQuery} />
          </span>
        )}
        {recency?.kind === "quiet" && (
          <AgentRecencyLabel recency={recency} className={rowStyles.rowQuiet} />
        )}
      </span>
    </>
  );
}

/** Model, why it was chosen, cumulative tokens across the subagent's turns,
 *  and the model's context window when known. Cumulative tokens are shown
 *  separately from the window (not as a fill percentage) because multi-turn
 *  subagents sum tokens across every internal call. Cost is not shown: the
 *  CLI reports one token total per subagent, not the input/output split a
 *  price needs. */
function SubagentFacts({ row }: { row: SubagentRow }) {
  const { t } = useTranslation("chat");
  if (!row.model && row.tokens === null && row.contextWindow === null) return null;
  const why = row.model
    ? row.model.source === "input"
      ? t("agent_model_source_input")
      : row.model.source === "definition"
        ? row.subagentType
          ? t("agent_model_source_definition", { type: row.subagentType })
          : t("agent_model_source_definition_default")
        : row.model.source === "parent"
          ? t("agent_model_source_parent")
          : row.model.source === "provider"
            ? t("agent_model_source_provider")
            : null
    : null;
  return (
    <dl className={rowStyles.facts}>
      {row.model && (
        <div className={rowStyles.fact}>
          <dt>{t("agent_fact_model")}</dt>
          <dd>
            <SubagentModelChip model={row.model} subagentType={row.subagentType} />
          </dd>
        </div>
      )}
      {why && (
        <div className={rowStyles.fact}>
          <dt>{t("agent_fact_why")}</dt>
          <dd className={rowStyles.factText}>{why}</dd>
        </div>
      )}
      {row.tokens !== null && (
        <div className={rowStyles.fact}>
          <dt>{t("agent_fact_tokens")}</dt>
          <dd className={rowStyles.factMono} title={t("agent_fact_tokens_hint")}>
            {formatTokens(row.tokens)}
          </dd>
        </div>
      )}
      {row.contextWindow !== null && (
        <div className={rowStyles.fact}>
          <dt>{t("agent_fact_context_window")}</dt>
          <dd className={rowStyles.factMono}>{formatTokens(row.contextWindow)}</dd>
        </div>
      )}
    </dl>
  );
}
