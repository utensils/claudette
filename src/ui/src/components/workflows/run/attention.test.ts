import { describe, expect, it } from "vitest";
import type { ActiveWorkflowRun } from "../../../types/workflowRuns";
import { workspace, WS } from "../../chat/bots/fixtures";
import { attentionFlagsByWorkspace, deriveNeedsYou } from "../../dashboard/dashboardModel";
import { repoAttention } from "../../sidebar/workspaceRowState";

const asking = (over: Partial<ActiveWorkflowRun> = {}) =>
  ({
    id: "run-1",
    workspace_id: WS,
    chat_session_id: "chat-1",
    status: "needs_owner",
    workflow_id: "careful-change",
    title: null,
    ...over,
  }) as ActiveWorkflowRun;

const input = (workflowRuns: ActiveWorkflowRun[]) => ({
  workspaces: [workspace()],
  sessionsByWorkspace: {},
  agentQuestions: {},
  agentApprovals: {},
  planApprovals: {},
  workflowRuns,
});

describe("a workflow that asks the owner", () => {
  it("marks its workspace on the dashboard and in the sidebar", () => {
    expect(deriveNeedsYou(input([asking()]))).toEqual([
      { kind: "question", workspaceId: WS, sessionId: "chat-1", summary: "Careful change" },
    ]);
    expect(attentionFlagsByWorkspace(input([asking()])).get(WS)).toEqual({ question: true, plan: false });
    const repo = repoAttention("repo-1", [workspace()], {}, new Set(), {}, {}, [asking()]);
    expect(repo.count).toBe(1);
  });

  it("marks nothing while it works", () => {
    const working = input([asking({ status: "running" })]);
    expect(deriveNeedsYou(working)).toEqual([]);
    expect(attentionFlagsByWorkspace(working).size).toBe(0);
  });
});
