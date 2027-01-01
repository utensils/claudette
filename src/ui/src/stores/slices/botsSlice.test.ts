import { beforeEach, describe, expect, it } from "vitest";
import { run, session, workspace } from "../../components/chat/bots/fixtures";
import { useAppStore } from "../useAppStore";

const store = () => useAppStore.getState();
const EDITOR = { run_id: "run-1", session_id: "tab-fixer", bot: "Fixer", kind: "bot" as const };
const kept = () => ({
  runs: Object.keys(store().workflowRuns),
  failed: Object.keys(store().workflowRunsFailed),
  editors: Object.keys(store().workspaceEditors),
  starting: Object.keys(store().botsStarting),
});
const only = (...ids: string[]) => ({
  runs: ids,
  failed: ids,
  editors: ids,
  starting: ids.map((id) => `chat-${id}`),
});

describe("the bots of a workspace that is removed", () => {
  beforeEach(() => {
    const ids = ["a", "b", "c"];
    const each = <T>(value: (id: string) => T) => Object.fromEntries(ids.map((id) => [id, value(id)]));
    useAppStore.setState({
      selectedWorkspaceId: null,
      workspaces: ids.map((id) => workspace({ id, repository_id: id === "c" ? "repo-2" : "repo-1" })),
      sessionsByWorkspace: each((id) => [session(`chat-${id}`, { workspace_id: id })]),
      workflowRuns: each((id) => [run({ workspace_id: id })]),
      workflowRunsFailed: each(() => true),
      workspaceEditors: each(() => EDITOR),
      botsStarting: Object.fromEntries(ids.map((id) => [`chat-${id}`, true])),
    });
  });

  it("go with the workspace", () => {
    store().removeWorkspace("a");
    expect(kept()).toEqual(only("b", "c"));
  });

  it("go with every workspace of a removed repository", () => {
    store().removeRepository("repo-1");
    expect(kept()).toEqual(only("c"));
  });

  it("do not come back from a read that ends later", () => {
    store().removeWorkspace("a");
    store().upsertWorkflowRuns("a", [run({ workspace_id: "a" })]);
    store().setWorkflowRunsFailed("a", true);
    store().setWorkspaceEditor("a", EDITOR);
    expect(kept()).toEqual(only("b", "c"));
  });
});
