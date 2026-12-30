// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ListedWorkflow, WorkflowDefinition } from "../../../types/workflowDefinitions";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(),
  getWorkflowDefinition: vi.fn<(id: string) => Promise<ListedWorkflow>>(),
  updateWorkflowDefinition: vi.fn(),
}));
vi.mock("../../../services/tauri", () => mocks);

import { WorkflowEditor, editingOf } from "./WorkflowEditor";
import { starterWorkflow } from "./workflowModel";

const withRetries = (retry: number): WorkflowDefinition => ({
  ...starterWorkflow([]),
  id: "mine",
  defaults: { failed: { retry, then: "ask_owner" } },
});
const listed = (definition: WorkflowDefinition, revision: string): ListedWorkflow => ({
  source: "app",
  id: "mine",
  definition,
  raw_json: null,
  issues: [],
  shadowed_by: null,
  origin_path: null,
  revision,
});

let host: HTMLDivElement;
let root: Root;
const onSaved = vi.fn();
const field = <T extends HTMLElement>(name: string) =>
  host.querySelector<T>(`[data-field="${name}"]`)!;
const retries = () => host.querySelector<HTMLInputElement>('input[type="number"]')!;
const settle = () => act(async () => new Promise((r) => setTimeout(r, 220)));
const click = (name: string) => act(async () => field<HTMLButtonElement>(name).click());

/** Edit version r1 to 7 retries, and have the save refused: r2 is stored by now. */
beforeEach(async () => {
  vi.clearAllMocks();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  const editing = editingOf(listed(withRetries(1), "r1"), withRetries(1));
  await act(async () =>
    root.render(<WorkflowEditor editing={editing} onSaved={onSaved} onCancel={vi.fn()} />),
  );
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(retries(), "7");
    retries().dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settle();
  mocks.updateWorkflowDefinition.mockRejectedValueOnce({ code: "workflow_changed", message: "x" });
  mocks.updateWorkflowDefinition.mockImplementation(async (_id, def) => def);
  await click("workflow.save");
  expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(7), {
    baseRevision: "r1",
  });
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("saving over a version stored meanwhile", () => {
  it("keeps the edits, and overwrites only when asked to", async () => {
    expect(onSaved).not.toHaveBeenCalled();
    expect(retries().value).toBe("7");
    await click("workflow.overwrite");
    expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(7), {
      overwrite: true,
    });
    expect(onSaved).toHaveBeenCalledWith("mine");
  });

  it("can continue from the version stored now", async () => {
    mocks.getWorkflowDefinition.mockResolvedValue(listed(withRetries(3), "r2"));
    await click("workflow.reload");
    expect(retries().value).toBe("3");
    await settle();
    await click("workflow.save");
    expect(mocks.updateWorkflowDefinition).toHaveBeenLastCalledWith("mine", withRetries(3), {
      baseRevision: "r2",
    });
  });

  it("keeps the edits when the workflow is gone", async () => {
    // Once an app workflow is deleted, its id can still name a built-in one.
    mocks.getWorkflowDefinition.mockResolvedValue({
      ...listed(withRetries(3), ""),
      source: "builtin",
    });
    await click("workflow.reload");
    expect(retries().value).toBe("7");
    expect(host.textContent).toContain("can't be loaded");
    expect(field("workflow.overwrite")).toBeTruthy();
  });
});
