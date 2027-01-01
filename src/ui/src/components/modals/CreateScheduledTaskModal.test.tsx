// @vitest-environment happy-dom

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { actUi, cleanupUi, renderUi } from "../ui/test-render";
import type { Repository } from "../../types/repository";
import type { Workspace } from "../../types/workspace";
import type { ScheduledTask } from "../../services/tauri";

const mocks = vi.hoisted(() => ({
  scheduleWakeup: vi.fn(),
  createCronRoutine: vi.fn(),
  updateScheduledRoutine: vi.fn(),
  listChatSessions: vi.fn(),
  listScheduledRoutines: vi.fn(),
  listScheduledTaskRuns: vi.fn(),
}));

vi.mock("../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../services/tauri")>();
  return {
    ...actual,
    scheduleWakeup: mocks.scheduleWakeup,
    createCronRoutine: mocks.createCronRoutine,
    updateScheduledRoutine: mocks.updateScheduledRoutine,
    listChatSessions: mocks.listChatSessions,
    listScheduledRoutines: mocks.listScheduledRoutines,
    listScheduledTaskRuns: mocks.listScheduledTaskRuns,
  };
});

import "../../i18n";
import { useAppStore } from "../../stores/useAppStore";
import { hasUnsavedWork } from "../../utils/unsavedWork";
import { CreateScheduledTaskModal } from "./CreateScheduledTaskModal";

function makeRepo(id: string, name: string): Repository {
  return {
    id,
    path: `/tmp/${name}`,
    name,
    icon: null,
    path_slug: name,
    created_at: "2026-01-01T00:00:00Z",
    setup_script: null,
    custom_instructions: null,
    sort_order: 0,
    branch_rename_preferences: null,
    setup_script_auto_run: false,
    base_branch: "main",
    default_remote: "origin",
    archive_script: null,
    archive_script_auto_run: false,
    required_inputs: null,
    path_valid: true,
    remote_connection_id: null,
  };
}

function makeWorkspace(id: string, repositoryId: string, name: string): Workspace {
  return {
    id,
    repository_id: repositoryId,
    name,
    branch_name: name,
    worktree_path: `/tmp/wt/${name}`,
    status: "Active",
    agent_status: "Idle",
    status_line: "",
    created_at: "2026-01-01T00:00:00Z",
    sort_order: 0,
    input_values: null,
    remote_connection_id: null,
  };
}

function setControlValue(el: HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement, value: string) {
  const proto = Object.getPrototypeOf(el);
  const descriptor = Object.getOwnPropertyDescriptor(proto, "value");
  descriptor?.set?.call(el, value);
  el.dispatchEvent(new Event("input", { bubbles: true }));
  el.dispatchEvent(new Event("change", { bubbles: true }));
}

describe("CreateScheduledTaskModal", () => {
  beforeEach(() => {
    mocks.scheduleWakeup.mockReset().mockResolvedValue({ id: "t1" });
    mocks.createCronRoutine.mockReset().mockResolvedValue({ id: "t2" });
    mocks.updateScheduledRoutine.mockReset().mockResolvedValue({ id: "t1" });
    mocks.listChatSessions.mockReset().mockResolvedValue([]);
    mocks.listScheduledRoutines.mockReset().mockResolvedValue([]);
    mocks.listScheduledTaskRuns.mockReset().mockResolvedValue([]);
    useAppStore.setState({
      activeModal: "createScheduledTask",
      modalData: {},
      repositories: [makeRepo("repo-1", "Claudette")],
      workspaces: [],
      selectedWorkspaceId: null,
      sessionsByWorkspace: {},
      sessionsLoadedByWorkspace: {},
      selectedSessionIdByWorkspaceId: {},
      disable1mContext: false,
      alternativeBackendsEnabled: false,
      codexEnabled: false,
      antigravityEnabled: false,
      agentBackends: [],
    });
  });

  afterEach(cleanupUi);

  it("allows scheduling a one-shot wakeup with a new workspace and pinned model even when the repo has no workspaces", async () => {
    await renderUi(<CreateScheduledTaskModal />);
    const selects = [...document.body.querySelectorAll("select")];
    expect(selects).toHaveLength(4);
    const [repoSelect, wsSelect, sessionSelect, modelSelect] = selects;

    expect(repoSelect.value).toBe("repo-1");
    expect(wsSelect.disabled).toBe(false);
    expect(wsSelect.value).toBe("__new_workspace__");
    expect(sessionSelect.disabled).toBe(true);
    expect(modelSelect.value).toBe("__default_model__");
    expect(mocks.listChatSessions).not.toHaveBeenCalled();

    // Pick a specific model for the new workspace run
    await actUi(() => setControlValue(modelSelect, "sonnet"));

    const textarea = document.body.querySelector("textarea")!;
    await actUi(() => setControlValue(textarea, "Triage open issues"));

    const submitBtn = [...document.body.querySelectorAll("button")].at(-1)!;
    expect(submitBtn.disabled).toBe(false);
    await actUi(() => submitBtn.click());

    expect(mocks.scheduleWakeup).toHaveBeenCalledTimes(1);
    expect(mocks.scheduleWakeup).toHaveBeenCalledWith(
      expect.objectContaining({
        repositoryId: "repo-1",
        createNewWorkspace: true,
        backendId: "anthropic",
        model: "sonnet",
        prompt: "Triage open issues",
      }),
    );
  });

  it("allows switching from an existing workspace to new workspace each run for a recurring cron loop", async () => {
    useAppStore.setState({
      repositories: [makeRepo("repo-1", "Claudette"), makeRepo("repo-2", "Other")],
      workspaces: [
        makeWorkspace("ws-1", "repo-1", "existing-ws"),
        makeWorkspace("ws-2", "repo-2", "other-ws"),
      ],
      selectedWorkspaceId: "ws-1",
      sessionsByWorkspace: { "ws-1": [] },
      sessionsLoadedByWorkspace: { "ws-1": true },
    });

    await renderUi(<CreateScheduledTaskModal />);
    const [repoSelect, wsSelect, sessionSelect] = [...document.body.querySelectorAll("select")];
    expect(wsSelect.value).toBe("ws-1");

    // Switch type to Recurring (cron)
    const cronRadio = document.body.querySelector<HTMLInputElement>('input[value="cron"]')!;
    await actUi(() => cronRadio.click());

    // Switch workspace to new workspace each run
    await actUi(() => setControlValue(wsSelect, "__new_workspace__"));
    expect(sessionSelect.disabled).toBe(true);

    // Switching repo preserves the explicit "new workspace each run" choice
    await actUi(() => setControlValue(repoSelect, "repo-2"));
    expect(wsSelect.value).toBe("__new_workspace__");

    // Fill cron expression and prompt
    const cronInput = document.body.querySelector<HTMLInputElement>('input[placeholder="0 9 * * 1-5"]')!;
    await actUi(() => setControlValue(cronInput, "0 9 * * 1-5"));
    const textarea = document.body.querySelector("textarea")!;
    await actUi(() => setControlValue(textarea, "Check dependencies"));

    const submitBtn = [...document.body.querySelectorAll("button")].at(-1)!;
    await actUi(() => submitBtn.click());

    expect(mocks.createCronRoutine).toHaveBeenCalledTimes(1);
    expect(mocks.createCronRoutine).toHaveBeenCalledWith(
      expect.objectContaining({
        repositoryId: "repo-2",
        createNewWorkspace: true,
        cronExpr: "0 9 * * 1-5",
        prompt: "Check dependencies",
        recurring: true,
      }),
    );
  });

  it("counts what was typed as unsaved", async () => {
    await renderUi(<CreateScheduledTaskModal />);
    const unsaved = () => hasUnsavedWork(useAppStore.getState());
    const textarea = document.body.querySelector("textarea")!;
    expect(unsaved()).toBe(false);
    await actUi(() => setControlValue(textarea, "Triage open issues"));
    expect(unsaved()).toBe(true);
    await actUi(() => setControlValue(textarea, ""));
    expect(unsaved()).toBe(false);
  });

  it("prefills and updates an un-run scheduled task in edit mode", async () => {
    const existing: ScheduledTask = {
      id: "task-edit-1",
      chat_session_id: null,
      workspace_id: null,
      repository_id: "repo-1",
      create_new_session: true,
      create_new_workspace: true,
      kind: "cron",
      name: "daily-triage",
      prompt: "Old prompt",
      reason: null,
      fire_at: null,
      cron_expr: "0 9 * * 1-5",
      recurring: true,
      enabled: true,
      created_at: "2026-12-01T00:00:00Z",
      updated_at: "2026-12-01T00:00:00Z",
      last_fired_at: null,
      next_fire_at: "2026-12-10T09:00:00Z",
      failure_count: 0,
      last_failed_at: null,
      last_error: null,
      disabled_reason: null,
      backend_id: "anthropic",
      model: "opus",
      human_schedule: null,
      last_run: null,
    };
    useAppStore.setState({
      modalData: { editTask: existing },
    });

    await renderUi(<CreateScheduledTaskModal />);
    const [repoSelect, wsSelect, , modelSelect] = [...document.body.querySelectorAll("select")];
    expect(repoSelect.value).toBe("repo-1");
    expect(wsSelect.value).toBe("__new_workspace__");
    expect(modelSelect.value).toBe("opus");

    const textarea = document.body.querySelector("textarea")!;
    expect(textarea.value).toBe("Old prompt");

    await actUi(() => setControlValue(modelSelect, "haiku"));
    await actUi(() => setControlValue(textarea, "Updated prompt"));

    const submitBtn = [...document.body.querySelectorAll("button")].at(-1)!;
    await actUi(() => submitBtn.click());

    expect(mocks.updateScheduledRoutine).toHaveBeenCalledTimes(1);
    expect(mocks.updateScheduledRoutine).toHaveBeenCalledWith(
      expect.objectContaining({
        id: "task-edit-1",
        kind: "cron",
        repositoryId: "repo-1",
        createNewWorkspace: true,
        backendId: "anthropic",
        model: "haiku",
        cronExpr: "0 9 * * 1-5",
        name: "daily-triage",
        prompt: "Updated prompt",
        recurring: true,
      }),
    );
    expect(mocks.createCronRoutine).not.toHaveBeenCalled();
    expect(mocks.scheduleWakeup).not.toHaveBeenCalled();
  });
});
