import { useEffect, useState } from "react";
import type { TFunction } from "i18next";
import { getWorkspaceUsageTotals } from "../../services/tauri/metrics";
import type { WorkspaceUsageTotals } from "../../types/metrics";
import { useAppStore } from "../../stores/useAppStore";
import { isAgentBusy } from "../../utils/agentStatus";
import { formatTokens } from "./formatTokens";
import { formatCost } from "./composer/formatCost";

/**
 * The workspace header's totals line: "3 chats · 2.8M tok · $7.90".
 * Returns null when there is nothing to show (no totals, or a workspace
 * with no chats and no usage yet).
 */
export function formatWorkspaceTotals(
  totals: WorkspaceUsageTotals | null | undefined,
  t: TFunction<"chat">,
): string | null {
  if (!totals) return null;
  const { chatCount, totalTokens, costUsd } = totals;
  if (chatCount <= 0 && totalTokens <= 0 && costUsd <= 0) return null;
  const parts = [t("header_totals_chats", { count: chatCount })];
  if (totalTokens > 0) {
    parts.push(t("header_totals_tokens", { tokens: formatTokens(totalTokens) }));
  }
  if (costUsd > 0) parts.push(formatCost(costUsd));
  return parts.join(" · ");
}

/**
 * Fetch one workspace's chat count, token and cost totals for the header.
 *
 * Fetches when the workspace is selected, busy or not, and again when its
 * agent stops running (a turn just finished and added usage); never when
 * a turn starts and never per streamed message.
 * A late response for a workspace the user has left is dropped, and a
 * rejected call (an older backend without the command) yields null so the
 * header simply hides the line.
 */
export function useWorkspaceUsageTotals(
  workspaceId: string | null,
): WorkspaceUsageTotals | null {
  const busy = useAppStore((s) => {
    if (!workspaceId) return false;
    const ws = s.workspaces.find((w) => w.id === workspaceId);
    return isAgentBusy(ws?.agent_status);
  });
  const [result, setResult] = useState<{
    workspaceId: string;
    totals: WorkspaceUsageTotals | null;
  } | null>(null);

  // Bumped when this workspace's agent goes from busy to idle: a turn just
  // finished and added usage. Becoming busy changes nothing, so selecting
  // an already-running workspace still loads its totals right away.
  const [turnEnd, setTurnEnd] = useState({ workspaceId, busy, count: 0 });
  if (turnEnd.workspaceId !== workspaceId || turnEnd.busy !== busy) {
    const settled = turnEnd.workspaceId === workspaceId && turnEnd.busy && !busy;
    setTurnEnd({ workspaceId, busy, count: turnEnd.count + (settled ? 1 : 0) });
  }
  const turnEndCount = turnEnd.count;

  useEffect(() => {
    if (!workspaceId) return;
    let cancelled = false;
    getWorkspaceUsageTotals([workspaceId])
      .then((byId) => {
        if (cancelled) return;
        setResult({ workspaceId, totals: byId?.[workspaceId] ?? null });
      })
      .catch(() => {
        if (cancelled) return;
        setResult({ workspaceId, totals: null });
      });
    return () => {
      cancelled = true;
    };
  }, [workspaceId, turnEndCount]);

  // Never show the previous workspace's totals while the new fetch runs.
  return result && result.workspaceId === workspaceId ? result.totals : null;
}
