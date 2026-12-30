// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { WorkflowList } from "../../../types/workflowDefinitions";
import { starterWorkflow } from "../workflows/workflowModel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  listWorkflowDefinitions: vi.fn<() => Promise<WorkflowList>>(),
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(async (def: unknown) => def),
  updateWorkflowDefinition: vi.fn(async (_id: string, def: unknown) => def),
  deleteWorkflowDefinition: vi.fn(async () => undefined),
  listBots: vi.fn(async () => ({ bots: [], repository_problem: null, workspace_trust: null })),
  listFactories: vi.fn(async () => []),
  listFactoryRecipeTemplates: vi.fn(async () => []),
  exportClaudetteBundle: vi.fn(async () => '{"schema":"claudette.bundle","version":1}'),
  previewClaudetteBundleImport: vi.fn(),
  applyClaudetteBundleImport: vi.fn(),
}));

vi.mock("../../../services/tauri", () => mocks);
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => undefined),
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: vi.fn(async () => null),
  open: vi.fn(async () => null),
}));

import { WorkflowsSettings } from "./WorkflowsSettings";

async function flush() {
  await act(async () => {
    await Promise.resolve();
    await new Promise((r) => setTimeout(r, 0));
  });
}

describe("WorkflowsSettings", () => {
  let host: HTMLDivElement;

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
    useAppStore.setState({
      repositories: [],
      workspaces: [],
      selectedWorkspaceId: null,
      claudetteChatDrawerOpen: false,
    });
    const builtin = starterWorkflow([]);
    builtin.id = "plan-to-pr";
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        {
          source: "builtin",
          id: "plan-to-pr",
          definition: builtin,
          raw_json: JSON.stringify(builtin, null, 2),
          issues: [],
          shadowed_by: null,
          origin_path: null,
        },
      ],
      repository_problem: null,
      repository_lua_workflow: null,
    });
  });

  afterEach(() => {
    host.remove();
  });

  it("renders built-in workflows, opens editor on New workflow, and hands off to Claudette Chat", async () => {
    const root = createRoot(host);
    await act(async () => {
      root.render(<WorkflowsSettings />);
    });
    await flush();

    expect(host.textContent).toContain("plan-to-pr");

    const chatBtn = host.querySelector<HTMLButtonElement>('[data-field="workflows.chat"]');
    expect(chatBtn).toBeTruthy();
    await act(async () => {
      chatBtn?.click();
    });
    expect(useAppStore.getState().claudetteChatDrawerOpen).toBe(true);

    const newBtn = host.querySelector<HTMLButtonElement>('[data-field="new"]');
    expect(newBtn).toBeTruthy();
    await act(async () => {
      newBtn?.click();
    });
    await flush();

    expect(host.querySelector('[data-testid="workflow-editor"]')).toBeTruthy();

    await act(async () => {
      root.unmount();
    });
  });

  it("deletes only the version listed, and shows the newer one instead", async () => {
    const mine = (step: string, revision: string): WorkflowList => {
      const definition = { ...starterWorkflow([]), id: "mine", start: step };
      return {
        workflows: [
          {
            source: "app",
            id: "mine",
            definition,
            raw_json: null,
            issues: [],
            shadowed_by: null,
            origin_path: null,
            revision,
          },
        ],
        repository_problem: null,
        repository_lua_workflow: null,
      };
    };
    mocks.listWorkflowDefinitions.mockResolvedValueOnce(mine("old", "r1"));
    mocks.listWorkflowDefinitions.mockResolvedValue(mine("new", "r2"));
    mocks.deleteWorkflowDefinition.mockRejectedValueOnce({ code: "workflow_changed", message: "x" });
    const root = createRoot(host);
    await act(async () => root.render(<WorkflowsSettings />));
    await flush();
    const press = async (name: string) => {
      await act(async () => host.querySelector<HTMLElement>(`[data-field="${name}"]`)!.click());
      await flush();
    };
    await press("delete");
    await press("delete-confirm");
    expect(mocks.deleteWorkflowDefinition).toHaveBeenLastCalledWith("mine", "r1");
    expect(host.textContent).toContain("mine was not deleted");
    expect(host.textContent).toContain("start: new");
    expect(host.querySelector('[data-field="delete-confirm"]')).toBeNull();
    await press("delete");
    await press("delete-confirm");
    expect(mocks.deleteWorkflowDefinition).toHaveBeenLastCalledWith("mine", "r2");
    await act(async () => root.unmount());
  });

  it("opens Export and Import modals from header actions", async () => {
    const root = createRoot(host);
    await act(async () => {
      root.render(<WorkflowsSettings />);
    });
    await flush();

    const exportBtn = host.querySelector<HTMLButtonElement>('[data-field="workflows.export"]');
    await act(async () => {
      exportBtn?.click();
    });
    await flush();
    expect(document.body.querySelector('[data-testid="bundle-export-modal"]')).toBeTruthy();

    const importBtn = host.querySelector<HTMLButtonElement>('[data-field="workflows.import"]');
    await act(async () => {
      importBtn?.click();
    });
    await flush();
    expect(document.body.querySelector('[data-testid="bundle-import-modal"]')).toBeTruthy();

    await act(async () => {
      root.unmount();
    });
  });
});
