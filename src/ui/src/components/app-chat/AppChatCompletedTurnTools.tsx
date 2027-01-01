import { memo, useMemo } from "react";
import type { AppChatMessage } from "../../services/tauri/appChat";
import type { ToolDisplayMode } from "../../stores/slices/settingsSlice";
import type { CompletedTurn } from "../../stores/useAppStore";
import { collapsedToolGroupKey } from "../chat/collapsedToolGroupKey";
import {
  groupToolActivitiesForDisplay,
  isFlatMarkerKind,
  type ToolActivityDisplayGroup,
} from "../chat/toolActivityGroups";
import { ToolActivityRow } from "../chat/ToolActivityRow";
import { TurnSummary } from "../chat/TurnSummary";
import { useCollapsedToolGroup } from "../chat/useCollapsedToolGroup";
import { APP_CHAT_SESSION_ID, toCompletedTurn } from "./appChatAdapter";

function CompletedToolGroup({
  turn,
  group,
  toolDisplayMode,
  worktreePath,
}: {
  turn: CompletedTurn;
  group: ToolActivityDisplayGroup;
  toolDisplayMode: ToolDisplayMode;
  worktreePath?: string | null;
}) {
  // Workflows and agent rollups default to expanded across the live→completed
  // boundary, matching `CompletedTurnGroup` and `ToolActivitiesSection`.
  const defaultCollapsed = group.kind !== "workflow" && group.kind !== "agents";
  const groupKey =
    collapsedToolGroupKey(group.activities, group.kind) ??
    `tools:__empty__:${turn.id}`;
  const [collapsed, setCollapsed] = useCollapsedToolGroup(
    APP_CHAT_SESSION_ID,
    groupKey,
    defaultCollapsed,
  );

  return (
    <TurnSummary
      turn={turn}
      activities={group.activities}
      label={group.label}
      inline={toolDisplayMode === "inline"}
      mcp={group.kind === "mcp"}
      kind={group.kind}
      sessionId={APP_CHAT_SESSION_ID}
      showFooter={false}
      collapsed={collapsed}
      onToggle={() => setCollapsed(!collapsed)}
      assistantText=""
      searchQuery=""
      worktreePath={worktreePath}
    />
  );
}

/**
 * Renders the tool calls recorded on a finalized `AppChatMessage` using the
 * exact same display-group partitioning, `TurnSummary`, and `ToolActivityRow`
 * components as workspace chats.
 */
export const AppChatCompletedTurnTools = memo(function AppChatCompletedTurnTools({
  msg,
  messageIndex,
  toolDisplayMode,
  worktreePath,
}: {
  msg: AppChatMessage;
  messageIndex: number;
  toolDisplayMode: ToolDisplayMode;
  worktreePath?: string | null;
}) {
  const turn = useMemo(
    () => toCompletedTurn(msg, messageIndex),
    [msg, messageIndex],
  );
  const displayGroups = useMemo(
    () => groupToolActivitiesForDisplay(turn.activities, toolDisplayMode),
    [turn.activities, toolDisplayMode],
  );

  if (displayGroups.length === 0) return null;

  return (
    <>
      {displayGroups.map((group) => {
        const first = group.activities[0];
        if (isFlatMarkerKind(group.kind) && first) {
          return (
            <ToolActivityRow
              key={`${msg.id}:${group.kind}:${first.toolUseId}`}
              sessionId={APP_CHAT_SESSION_ID}
              activity={first}
              searchQuery=""
              worktreePath={worktreePath}
              inline={toolDisplayMode === "inline"}
            />
          );
        }
        return (
          <CompletedToolGroup
            key={`${msg.id}:${group.key}`}
            turn={turn}
            group={group}
            toolDisplayMode={toolDisplayMode}
            worktreePath={worktreePath}
          />
        );
      })}
    </>
  );
});
