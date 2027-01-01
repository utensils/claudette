import type { AppState } from "../../stores/useAppStore";
import type { Workspace } from "../../types";
import type { WorkflowRunAgent, WorkflowRunDetail } from "../../types/workflowRuns";
import { botRunState, currentAgents, sessionAsks, type BotRunState } from "../chat/bots/botRunModel";
import { storedTimeMs } from "../chat/proposalPlacement";

/** One task per request, even when several bots take part or a bot retries. */
export interface BotTask {
  run: WorkflowRunDetail;
  workspace: Workspace;
  state: BotRunState;
  agents: WorkflowRunAgent[];
}

export function isBotWorkspace(workspace: Workspace): boolean {
  return workspace.status === "Active" && workspace.remote_connection_id === null;
}

type BotHomeSnapshot = Pick<
  AppState,
  "workspaces" | "workflowRuns" | "sessionsByWorkspace" | "agentQuestions" | "planApprovals" | "agentApprovals"
>;

function lastUpdate({ run }: BotTask): number {
  const updated = storedTimeMs(run.updated_at);
  return Number.isFinite(updated) ? updated : storedTimeMs(run.created_at) || 0;
}

export function botTasks(snapshot: BotHomeSnapshot): BotTask[] {
  const tasks: BotTask[] = [];
  for (const workspace of snapshot.workspaces) {
    if (!isBotWorkspace(workspace)) continue;
    // The shared store already merges repeated deliveries by run id.
    for (const run of snapshot.workflowRuns[workspace.id] ?? []) {
      if (run.workspace_id !== workspace.id) continue;
      const agents = currentAgents(run);
      const asking = new Set<string>();
      if (!run.ended_at) {
        for (const { chat_session_id: id } of agents) {
          if (id && sessionAsks(snapshot, workspace.id, id)) asking.add(id);
        }
      }
      tasks.push({ run, workspace, agents, state: botRunState(run, asking) });
    }
  }
  return tasks.sort((a, b) => lastUpdate(b) - lastUpdate(a) || a.run.id.localeCompare(b.run.id));
}
