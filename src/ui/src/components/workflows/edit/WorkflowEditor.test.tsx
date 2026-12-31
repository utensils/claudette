// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import { hasUnsavedWork } from "../../../utils/unsavedWork";
import type { WorkflowDefinition, WorkflowDefinitionError } from "../../../types/workflowDefinitions";

const mocks = vi.hoisted(() => ({
  validateWorkflowDefinition: vi.fn<(def: WorkflowDefinition) => Promise<WorkflowDefinitionError[]>>(),
  createWorkflowDefinition: vi.fn(async (def: WorkflowDefinition) => def),
  getWorkflowDefinition: vi.fn(),
  updateWorkflowDefinition: vi.fn(async (_id: string, def: WorkflowDefinition) => def),
}));
vi.mock("../../../services/tauri", () => mocks);

import { everyField, withUnknownFields } from "./fixtures";
import { lineOfStep } from "./jsonText";
import { listedOf, renderEditor, type Editor } from "./testKit";
import { editingOf } from "./WorkflowEditor";

/** The core's answer for the two things these tests break. */
async function validate(def: WorkflowDefinition): Promise<WorkflowDefinitionError[]> {
  return Object.entries(def.steps).flatMap(([step, s]) => [
    ...(s.type === "agents" && !s.choose && (s.use ?? []).length === 0 ? [{ code: "no_agents", step }] : []),
    ...(s.type === "end"
      ? []
      : Object.entries(s.on ?? {})
          .filter(([, to]) => to !== "ask_owner" && !def.steps[to])
          .map(([outcome, target]) => ({ code: "unknown_target", step, outcome, target }))),
  ]);
}

let editor: Editor;
const open = async (definition: WorkflowDefinition = everyField()) => {
  editor = await renderEditor(editingOf(listedOf(definition, "r1"), definition));
  await editor.settle();
  return editor;
};
const saved = () => mocks.updateWorkflowDefinition.mock.calls.at(-1)![1];
const saveButton = () => editor.field<HTMLButtonElement>("workflow.save");
const status = () => editor.$('[role="status"]')!.textContent;
const openJson = () =>
  act(async () =>
    [...editor.host.querySelectorAll<HTMLButtonElement>('[role="radio"]')]
      .find((b) => b.textContent === "JSON")!
      .click(),
  );
const json = () => editor.field<HTMLTextAreaElement>("workflow.json").value;
const typeJson = (text: string) => editor.put('[data-field="workflow.json"]', text);
const step = (id: string) => act(async () => editor.$(`button[data-step="${id}"]`)!.click());
const pressUndo = (target: Element, shiftKey = false) =>
  act(async () => {
    target.dispatchEvent(new KeyboardEvent("keydown", { key: "z", metaKey: true, shiftKey, bubbles: true }));
  });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.validateWorkflowDefinition.mockImplementation(validate);
  useAppStore.setState({ workflowsOpen: true, settingsOpen: false, activeModal: null });
});
afterEach(() => editor.unmount());

describe("editing a workflow", () => {
  it("saves every other field as it was, also ones it does not know", async () => {
    await open(withUnknownFields());
    await editor.put('[data-field="step.title"]', "Plan it");
    await editor.settle();
    await editor.click("workflow.save");
    const want = withUnknownFields();
    want.steps.plan.title = "Plan it";
    expect(saved()).toStrictEqual(want);
  });

  it("adds a step on a result, shows its problem on it, and saves once that is fixed", async () => {
    await open();
    await step("check");
    await editor.click("step.add.way");
    await editor.click("step.add.agents");
    await editor.settle();
    expect(status()).toBe("1 thing to fix before you can save");
    expect(saveButton().disabled).toBe(true);
    expect(document.activeElement).toBe(editor.field("step.title"));
    expect(editor.$('button[data-step="agents_step"]')!.textContent).toContain("names no bot");

    // The problem leads back to its step.
    await step("plan");
    await editor.click("problem");
    expect(document.activeElement).toBe(editor.field("panel.heading"));
    expect(editor.field("panel.heading").textContent).toBe("New bot step");

    await openJson();
    const def = JSON.parse(json()) as WorkflowDefinition;
    expect(def.steps.check).toMatchObject({ on: { passed: "agents_step", failed: "fix" } });
    expect(def.steps.agents_step).toMatchObject({ on: { answered: "review" } });
    if (def.steps.agents_step.type === "agents") def.steps.agents_step.use = ["reviewer"];
    await typeJson(JSON.stringify(def));
    await editor.settle();
    await editor.click("workflow.save");
    expect(saved()).toStrictEqual(def);
    expect(editor.onSaved).toHaveBeenCalled();
  });

  it("shows what a deleted step leaves dangling", async () => {
    await open();
    await step("check");
    await editor.click("step.delete");
    await editor.settle();
    expect(status()).toBe("2 things to fix before you can save");
    expect(document.activeElement).toBe(editor.field("panel.heading"));
    expect(saveButton().disabled).toBe(true);
  });

  it("asks only the newest question, and never saves on an old answer", async () => {
    await open();
    const answers: ((issues: WorkflowDefinitionError[]) => void)[] = [];
    mocks.validateWorkflowDefinition.mockImplementation(() => new Promise((r) => answers.push(r)));
    await editor.put('[data-field="step.title"]', "One");
    // Before the core has answered, even the last "valid" does not count.
    expect(saveButton().disabled).toBe(true);
    await editor.settle();
    await editor.put('[data-field="step.title"]', "Two");
    await editor.settle();
    expect(answers).toHaveLength(2);
    await act(async () => answers[1]([{ code: "never_finishes" }]));
    await act(async () => answers[0]([]));
    expect(status()).toBe("1 thing to fix before you can save");
    await editor.click("workflow.save");
    expect(mocks.updateWorkflowDefinition).not.toHaveBeenCalled();
  });

  it("takes a definition the core cannot read as a problem, on the step it can find", async () => {
    await open();
    mocks.validateWorkflowDefinition.mockImplementation(async (def) => {
      if ("build" in def.steps) throw "invalid args: missing field `stage`";
      return [];
    });
    await editor.put('[data-field="step.title"]', "One");
    await editor.settle();
    await editor.settle();
    expect(saveButton().disabled).toBe(true);
    const problem = editor.field("problem").textContent!;
    expect(problem).toContain("Step Build");
    expect(problem).toContain("missing field `stage`");
    expect(problem).not.toMatch(/^Line/);

    // Where the JSON is in view, the problem also says where the step is.
    await act(async () => {
      editor.host.querySelectorAll<HTMLButtonElement>("button").forEach((b) => {
        if (b.textContent === "JSON") b.click();
      });
    });
    const text = editor.field<HTMLTextAreaElement>("workflow.json").value;
    const line = text.split("\n").findIndex((l) => l.startsWith('    "build":')) + 1;
    expect(editor.field("problem").textContent).toContain(`Line ${line}: Step Build`);
  });

  it("says so when what the core cannot read is in no step, even with only one", async () => {
    mocks.validateWorkflowDefinition.mockImplementation(async () => {
      throw "invalid args: unknown field `extra`";
    });
    await open();
    await editor.settle();
    await editor.settle();
    await act(async () => {
      editor.host.querySelectorAll<HTMLButtonElement>("button").forEach((b) => {
        if (b.textContent === "JSON") b.click();
      });
    });
    const problem = editor.field("problem").textContent!;
    expect(problem).toContain("about the whole file");
    expect(problem).not.toContain("Step ");
  });

  it("finds the line of a step whose id is also written inside an earlier one", () => {
    const text = JSON.stringify(
      { start: "a", steps: { a: { on: { stop: "stop" }, run: ["on:"] }, stop: {}, on: {} } },
      null,
      2,
    );
    const at = (key: string) => text.split("\n").findIndex((l) => l.startsWith(`    "${key}":`)) + 1;
    expect(lineOfStep(text, "stop")).toBe(at("stop"));
    expect(lineOfStep(text, "on")).toBe(at("on"));
    expect(lineOfStep(text, "run")).toBeNull();
  });

  it("keeps the focus in the panel when undo takes the focused control away", async () => {
    await open();
    await editor.click("workflow.settings");
    await editor.click("step.add.first");
    await act(async () => {
      editor.host.ownerDocument.querySelector<HTMLButtonElement>('[role="menuitem"]')!.click();
    });
    const control = editor.field("step.delete");
    control.focus();
    await act(async () => {
      control.dispatchEvent(new KeyboardEvent("keydown", { key: "z", metaKey: true, bubbles: true }));
    });
    expect(document.activeElement).toBe(editor.field("panel.heading"));
  });

  it("undoes and redoes every kind of change, but leaves a field its own undo", async () => {
    await open();
    await editor.put('[data-field="step.title"]', "Plan it");
    await pressUndo(editor.field("step.title"));
    expect(editor.field<HTMLInputElement>("step.title").value).toBe("Plan it");
    await step("check");
    await editor.click("step.delete");
    await openJson();
    const def = JSON.parse(json()) as WorkflowDefinition;
    await typeJson(JSON.stringify({ ...def, description: "Typed." }));
    await editor.click("workflow.undo");
    await editor.click("workflow.undo");
    await pressUndo(document.body);
    expect(JSON.parse(json())).toStrictEqual(everyField());
    await pressUndo(document.body, true);
    expect(JSON.parse(json()).steps.plan.title).toBe("Plan it");
    await editor.click("workflow.redo");
    await editor.click("workflow.redo");
    expect(JSON.parse(json()).description).toBe("Typed.");
    expect(JSON.parse(json()).steps).not.toHaveProperty("check");
  });

  it("leaves undo alone while another view is shown", async () => {
    await open();
    await editor.put('[data-field="step.title"]', "Plan it");
    useAppStore.setState({ workflowsOpen: false });
    await pressUndo(document.body);
    expect(editor.field<HTMLInputElement>("step.title").value).toBe("Plan it");
  });

  it("keeps typed JSON that does not read, and the last map that did", async () => {
    await open();
    await openJson();
    const spaced = `\n${json()}\n`;
    await typeJson(spaced);
    await typeJson('{ "id": ');
    await editor.settle();
    expect(saveButton().disabled).toBe(true);
    expect(status()).toBe("1 thing to fix before you can save");
    await act(async () =>
      [...editor.host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === "Map")!.click(),
    );
    expect(editor.$('button[data-step="check"]')).toBeTruthy();
    expect(editor.field("step.title").closest("fieldset")!.disabled).toBe(true);
    await openJson();
    expect(json()).toBe('{ "id": ');
    await editor.click("workflow.json.discard");
    expect(JSON.parse(json())).toStrictEqual(everyField());
    // Looking at another view changed nothing, so leaving asks nothing.
    await editor.click("workflow.cancel");
    expect(editor.onCancel).toHaveBeenCalled();
  });

  it("asks before an edit would be lost, and only then", async () => {
    await open();
    const unload = () => {
      const event = new Event("beforeunload", { cancelable: true });
      window.dispatchEvent(event);
      // Quitting asks when reloading does.
      expect(hasUnsavedWork(useAppStore.getState())).toBe(event.defaultPrevented);
      return event.defaultPrevented;
    };
    expect(unload()).toBe(false);
    await editor.put('[data-field="step.title"]', "Plan it");
    expect(unload()).toBe(true);
    for (const way of ["back", "workflow.cancel"]) {
      await editor.click(way);
      expect(editor.onCancel).not.toHaveBeenCalled();
      await editor.click("leave.keep");
    }
    await editor.click("back");
    await editor.click("leave.discard");
    expect(editor.onCancel).toHaveBeenCalledTimes(1);
  });
});
