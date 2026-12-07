import { useMemo } from "react";
import { useAppStore } from "../../stores/useAppStore";
import type { useWorkspaceTaskHistory } from "../../hooks/useWorkspaceTaskHistory";
import { TaskList } from "./TaskList";
import { deriveAgentProcesses } from "./agentsPanelModel";
import styles from "./AgentsPanel.module.css";

interface AgentsPanelProps {
  workspaceId: string;
  taskHistory: ReturnType<typeof useWorkspaceTaskHistory>;
}

/**
 * The right rail's Agents tab (stored id `tasks`), one scroll pane in the
 * design's order: the current checklist, agents (launched agents,
 * sub-agents, teammate lanes), then processes (background processes, the
 * chat's live process tree), then history. TaskList lays it out; this
 * derives the workspace's background processes for it.
 */
export function AgentsPanel({ workspaceId, taskHistory }: AgentsPanelProps) {
  // The whole map changes only when a background task is added, updated or
  // removed, not on streamed messages; derive this workspace's rows here.
  const bySession = useAppStore((s) => s.agentBackgroundTasksBySessionId);
  const processes = useMemo(
    () => deriveAgentProcesses(bySession, workspaceId),
    [bySession, workspaceId],
  );

  return (
    <div className={styles.panel}>
      <TaskList
        taskHistory={taskHistory}
        workspaceId={workspaceId}
        backgroundProcesses={processes}
      />
    </div>
  );
}
