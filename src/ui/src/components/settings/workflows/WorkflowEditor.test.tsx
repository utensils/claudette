// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { WorkflowDefinition } from "../../../types/workflowDefinitions";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  validateWorkflowDefinition: vi.fn(async () => []),
  createWorkflowDefinition: vi.fn(async (def: WorkflowDefinition) => def),
  updateWorkflowDefinition: vi.fn(async (_id: string, def: WorkflowDefinition) => def),
}));
vi.mock("../../../services/tauri", () => mocks);

import { WorkflowEditor } from "./WorkflowEditor";

const definition: WorkflowDefinition = {
  version: 1,
  id: "mine",
  title: "My flow",
  description: "Runs the checks.",
  start: "checks",
  defaults: { failed: { retry: 1, then: "ask_owner" } },
  steps: {
    checks: {
      type: "command",
      title: "Run the checks",
      stage: "in_flight",
      run: ["make", "check"],
      needs_approval: false,
      timeout_minutes: 30,
      on: { passed: "done", failed: "done" },
    },
    done: { type: "end", title: "All done", stage: "done" },
  },
};

describe("WorkflowEditor", () => {
  let host: HTMLDivElement;
  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
  });
  afterEach(() => host.remove());

  it("keeps titles, the description and time limits when the steps are edited", async () => {
    const root = createRoot(host);
    await act(async () => {
      root.render(
        <WorkflowEditor
          editing={{ originalId: "mine", revision: "r1", definition }}
          onSaved={vi.fn()}
          onCancel={vi.fn()}
        />,
      );
    });
    for (const [step, stage] of [
      ["checks", "in_review"],
      ["done", "backlog"],
    ]) {
      const select = host.querySelector<HTMLSelectElement>(`[data-step="${step}"] select`);
      await act(async () => {
        if (select) select.value = stage;
        select?.dispatchEvent(new Event("change", { bubbles: true }));
      });
    }
    await act(async () => {
      await new Promise((r) => setTimeout(r, 220));
    });
    await act(async () => {
      host.querySelector<HTMLButtonElement>('[data-field="workflow.save"]')?.click();
    });

    const expected = structuredClone(definition);
    expected.steps.checks.stage = "in_review";
    expected.steps.done.stage = "backlog";
    expect(mocks.updateWorkflowDefinition).toHaveBeenCalledWith("mine", expected, {
      baseRevision: "r1",
    });
    await act(async () => root.unmount());
  });
});
