import { beforeEach, describe, expect, it } from "vitest";
import { useAppStore } from "../useAppStore";
import type { ChatSession } from "../../types/chat";
import type { Repository } from "../../types/repository";
import type { Workspace } from "../../types/workspace";

function makeSession(id: string, wsId: string): ChatSession {
  return {
    id,
    workspace_id: wsId,
    session_id: null,
    name: `session-${id}`,
    name_edited: false,
    turn_count: 0,
    sort_order: 0,
    status: "Active",
    created_at: "2026-01-01T00:00:00Z",
    archived_at: null,
    cli_invocation: null,
    agent_status: "Idle",
    needs_attention: false,
    attention_kind: null,
  };
}

function makeWorkspace(id: string, repoId: string): Workspace {
  return {
    id,
    repository_id: repoId,
    name: `ws-${id}`,
    branch_name: "main",
    worktree_path: `/tmp/${id}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function makeRepository(id: string): Repository {
  return {
    id,
    name: `repo-${id}`,
    path: `/tmp/repo-${id}`,
    path_slug: `repo-${id}`,
    icon: null,
    created_at: "2026-01-01T00:00:00Z",
    setup_script: null,
    custom_instructions: null,
    sort_order: 0,
    branch_rename_preferences: null,
    setup_script_auto_run: false,
    archive_script: null,
    archive_script_auto_run: false,
    base_branch: "main",
    default_remote: "origin",
    required_inputs: null,
    path_valid: true,
    remote_connection_id: null,
  };
}

const LONG_LINES = Array.from({ length: 12 }, (_, i) => `line-${i}`).join("\n");

describe("composerPastedTextSlice", () => {
  beforeEach(() => {
    useAppStore.setState({
      composerPastedTextBySession: {},
      sessionsByWorkspace: {},
      workspaces: [],
      repositories: [],
    });
  });

  it("assigns monotonic paste numbers per session and resets on clear", () => {
    const s = useAppStore.getState();
    const first = s.addComposerPastedText("s-1", LONG_LINES);
    const second = s.addComposerPastedText("s-1", "a".repeat(1200));
    const other = s.addComposerPastedText("s-2", LONG_LINES);

    expect(first.id).toBe(1);
    expect(first.token).toBe("[Pasted text #1 +11 lines]");
    expect(second.id).toBe(2);
    expect(second.token).toBe("[Pasted text #2 · 1200 chars]");
    expect(other.id).toBe(1);

    s.clearComposerPastedTexts("s-1");
    expect(useAppStore.getState().composerPastedTextBySession["s-1"]).toBeUndefined();
    expect(useAppStore.getState().composerPastedTextBySession["s-2"]?.blocks).toHaveLength(1);

    const afterClear = useAppStore.getState().addComposerPastedText("s-1", LONG_LINES);
    expect(afterClear.id).toBe(1);
  });

  it("drops pasted blocks when a session, workspace, or repository is removed", () => {
    const s = useAppStore.getState();
    useAppStore.setState({
      repositories: [makeRepository("r-1")],
      workspaces: [makeWorkspace("w-1", "r-1"), makeWorkspace("w-2", "r-1")],
      sessionsByWorkspace: {
        "w-1": [makeSession("s-1", "w-1"), makeSession("s-2", "w-1")],
        "w-2": [makeSession("s-3", "w-2")],
      },
    });
    s.addComposerPastedText("s-1", LONG_LINES);
    s.addComposerPastedText("s-2", LONG_LINES);
    s.addComposerPastedText("s-3", LONG_LINES);

    useAppStore.getState().removeChatSession("s-1");
    expect(useAppStore.getState().composerPastedTextBySession["s-1"]).toBeUndefined();
    expect(useAppStore.getState().composerPastedTextBySession["s-2"]).toBeDefined();

    useAppStore.getState().removeWorkspace("w-1");
    expect(useAppStore.getState().composerPastedTextBySession["s-2"]).toBeUndefined();
    expect(useAppStore.getState().composerPastedTextBySession["s-3"]).toBeDefined();

    useAppStore.getState().removeRepository("r-1");
    expect(useAppStore.getState().composerPastedTextBySession["s-3"]).toBeUndefined();
  });
});
