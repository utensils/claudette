// @vitest-environment happy-dom
import "../../../i18n";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";

const mocks = vi.hoisted(() => ({
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(),
  getWorkflowDefinition: vi.fn<(id: string) => Promise<ListedWorkflow>>(),
  updateWorkflowDefinition: vi.fn(),
}));
vi.mock("../../../services/tauri", () => mocks);

import { starterWorkflow } from "./create";
import { listedOf, renderEditor, type Editor } from "./testKit";
import { editingOf } from "./WorkflowEditor";

const withRetries = (retry: number): WorkflowDefinition => ({
  ...starterWorkflow([]),
  id: "mine",
  defaults: { failed: { retry, then: "ask_owner" } },
});

let editor: Editor;
const retries = () => editor.field<HTMLSelectElement>("workflow.retry");

/** Edit version r1 to 7 retries, and have the save refused: r2 is stored by now. */
beforeEach(async () => {
  vi.clearAllMocks();
  editor = await renderEditor(editingOf(listedOf(withRetries(1), "r1"), withRetries(1)));
  await editor.click("workflow.settings");
  await editor.put('[data-field="workflow.retry"]', "7");
  await editor.settle();
  mocks.updateWorkflowDefinition.mockRejectedValueOnce({ code: "workflow_changed", message: "x" });
  mocks.updateWorkflowDefinition.mockImplementation(async (_id, def) => def);
  await editor.click("workflow.save");
  expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(7), {
    baseRevision: "r1",
  });
});

afterEach(() => editor.unmount());

describe("saving over a version stored meanwhile", () => {
  it("keeps the edits, and overwrites only when asked to", async () => {
    expect(editor.onSaved).not.toHaveBeenCalled();
    expect(retries().value).toBe("7");
    await editor.click("workflow.overwrite");
    expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(7), {
      overwrite: true,
    });
    expect(editor.onSaved).toHaveBeenCalledWith("mine");
  });

  it("can continue from the version stored now", async () => {
    mocks.getWorkflowDefinition.mockResolvedValue(listedOf(withRetries(3), "r2"));
    await editor.click("workflow.reload");
    expect(retries().value).toBe("3");
    // Undoing to the dropped edit would put it over the version just loaded.
    await editor.click("workflow.undo");
    expect(retries().value).toBe("3");
    await editor.settle();
    await editor.click("workflow.save");
    expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(3), {
      baseRevision: "r2",
    });
  });

  it("keeps the edits when the workflow is gone", async () => {
    // Once an app workflow is deleted, its id can still name a built-in one.
    mocks.getWorkflowDefinition.mockResolvedValue({
      ...listedOf(withRetries(3), ""),
      source: "builtin",
    });
    await editor.click("workflow.reload");
    expect(retries().value).toBe("7");
    expect(editor.host.textContent).toContain("can't be loaded");
    expect(editor.field("workflow.overwrite")).toBeTruthy();
  });
});
