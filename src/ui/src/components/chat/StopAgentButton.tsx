import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../../stores/useAppStore";
import { stopAgentBackgroundTask } from "../../services/tauri/pty";
import { debugChat } from "../../utils/chatDebug";
import { Button, Icon } from "../ui";

/**
 * Stop one or more running background subagents through the background-task
 * stop path, surfacing failures as a toast. Hidden when nothing can be stopped.
 */
export function StopAgentsButton({
  sessionId,
  taskIds,
  mode = "all",
  agentTitle,
  compact = false,
}: {
  sessionId: string;
  taskIds: readonly string[];
  mode?: "all" | "single";
  /** Used for the accessible label in single-agent mode. */
  agentTitle?: string;
  /** Icon-only button for tight rows like the right-sidebar pane. */
  compact?: boolean;
}) {
  const { t } = useTranslation("chat");
  const [stopping, setStopping] = useState(false);
  if (taskIds.length === 0) return null;

  const stop = () => {
    setStopping(true);
    void Promise.allSettled(
      taskIds.map((taskId) => stopAgentBackgroundTask(sessionId, taskId)),
    ).then((results) => {
      setStopping(false);
      const failures = results.filter(
        (result): result is PromiseRejectedResult => result.status === "rejected",
      );
      if (failures.length === 0) return;
      for (const failure of failures) {
        debugChat("agents", "stop agent failed", { error: String(failure.reason) });
      }
      useAppStore.getState().addToast(
        t("agents_stop_all_failed", { count: failures.length, error: String(failures[0].reason) }),
      );
    });
  };

  const ariaLabel =
    mode === "single"
      ? t("agent_stop_aria", { title: agentTitle || t("agent_stop") })
      : t("agents_stop_all_aria", { count: taskIds.length });

  return (
    <Button
      variant={mode === "single" ? "ghost" : "secondary"}
      size="sm"
      icon={<Icon name="stop" size={12} />}
      disabled={stopping}
      onClick={stop}
      aria-label={ariaLabel}
      title={ariaLabel}
    >
      {compact ? undefined : mode === "single" ? t("agent_stop") : t("agents_stop_all")}
    </Button>
  );
}
