// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedBot } from "../../../types/bots";
import type { WorkflowDefinition, WorkflowDefinitionError } from "../../../types/workflowDefinitions";

const mocks = vi.hoisted(() => ({
  validateWorkflowDefinition: vi.fn<(def: WorkflowDefinition) => Promise<WorkflowDefinitionError[]>>(),
  createWorkflowDefinition: vi.fn(),
  getWorkflowDefinition: vi.fn(),
  updateWorkflowDefinition: vi.fn<(id: string, def: WorkflowDefinition) => Promise<WorkflowDefinition>>(),
}));
vi.mock("../../../services/tauri", () => mocks);

/** Makes the map fail to draw, when a test says so. */
const broken = vi.hoisted(() => ({ map: false }));
vi.mock("../map", async (real) => {
  const map = await real<typeof import("../map")>();
  return {
    ...map,
    WorkflowMap: (props: Parameters<typeof map.WorkflowMap>[0]) => {
      if (broken.map) throw new Error("cannot draw");
      return <map.WorkflowMap {...props} />;
    },
  };
});

import { everyField } from "./fixtures";
import { evidenceBefore, stepsBefore } from "./reach";
import { listedOf, renderEditor, type Editor } from "./testKit";
import { editingOf } from "./WorkflowEditor";

const bot = (handle: string, access: ListedBot["access"]): ListedBot => ({
  source: "app",
  handle,
  bot: null,
  issues: [],
  shadowed_by: null,
  unavailable: null,
  approval: "not_needed",
  access,
  fingerprint: null,
});
const bots = { bots: [bot("planner", "full"), bot("implementer", "readonly")], partial: false };

let editor: Editor;
async function open(definition: WorkflowDefinition = everyField(), over: { changed?: boolean } = {}) {
  editor = await renderEditor({ ...editingOf(listedOf(definition, "r1"), definition), ...over }, bots);
  await editor.settle();
}

const radio = (name: string) =>
  [...editor.host.querySelectorAll<HTMLButtonElement>('[role="radio"]')].find((b) => b.textContent === name)!;
const press = (el: HTMLElement) => act(async () => el.click());
const step = (id: string) => press(editor.$(`button[data-step="${id}"]`)!);
/** What would be saved now. */
async function draft(): Promise<WorkflowDefinition> {
  await press(radio("JSON"));
  const def = JSON.parse(editor.field<HTMLTextAreaElement>("workflow.json").value) as WorkflowDefinition;
  await press(radio("Map"));
  return def;
}
/** Remove with the keyboard: focus the control, then use it. */
async function use(name: string) {
  const control = editor.field(name);
  control.focus();
  await press(control);
}
const focused = () => (document.activeElement as HTMLElement).dataset.field;

beforeEach(() => {
  vi.clearAllMocks();
  broken.map = false;
  mocks.validateWorkflowDefinition.mockResolvedValue([]);
  mocks.updateWorkflowDefinition.mockImplementation(async (_id, def) => def);
  useAppStore.setState({ workflowsOpen: true, settingsOpen: false, activeModal: null });
});
afterEach(async () => {
  await editor.unmount();
  vi.restoreAllMocks();
});

describe("while a save runs", () => {
  async function saving() {
    let done = () => {};
    mocks.updateWorkflowDefinition.mockImplementation(
      (_id, def) => new Promise((resolve) => (done = () => resolve(def))),
    );
    await editor.click("workflow.save");
    return () => act(async () => done());
  }

  it("changes nothing and cannot be left", async () => {
    await open();
    await editor.put('[data-field="step.title"]', "Before");
    await editor.settle();
    const done = await saving();
    expect(editor.$<HTMLFieldSetElement>("fieldset")!.disabled).toBe(true);
    for (const name of ["back", "workflow.cancel"]) {
      expect(editor.field<HTMLButtonElement>(name).disabled, name).toBe(true);
      await editor.click(name);
    }
    await editor.click("workflow.undo");
    expect(editor.$('[data-field="step.add"]')).toBeNull();
    expect(editor.field<HTMLInputElement>("step.title").value).toBe("Before");
    await press(radio("JSON"));
    const text = editor.field<HTMLTextAreaElement>("workflow.json");
    expect(text.readOnly).toBe(true);
    const was = text.value;
    await editor.put('[data-field="workflow.json"]', was.replace("Before", "After"));
    expect(editor.field<HTMLTextAreaElement>("workflow.json").value).toBe(was);
    expect(editor.onCancel).not.toHaveBeenCalled();
    await done();
    expect(editor.onSaved).toHaveBeenCalled();
  });

  it("gives Save its focus back when it is refused", async () => {
    await open();
    mocks.updateWorkflowDefinition.mockRejectedValue("invalid args `definition` for command `update_workflow_definition`: nope");
    await use("workflow.save");
    expect(focused()).toBe("workflow.save");
    expect(editor.$('[role="alert"]')!.textContent).toBe("nope");
  });
});

describe("the step's form", () => {
  it("says where a bot's access and the step disagree", async () => {
    await open();
    expect(editor.$('[data-testid="bot-access"]')!.textContent).toContain("This bot can edit files");
    await step("build");
    expect(editor.$('[data-testid="bot-access"]')!.textContent).toContain("This bot can only read");
  });

  it("says a limit counts every run", async () => {
    await open();
    await step("fix");
    const rounds = editor.field("step.rounds");
    expect(editor.$(`label[for="${rounds.id}"]`)!.textContent).toBe("Run at most");
  });

  it("switches the approval a command waits for", async () => {
    await open();
    await step("check");
    await press(editor.$('[role="switch"]')!);
    expect((await draft()).steps.check).toMatchObject({ needs_approval: true });
  });

  it("has bots or a plugin, never both", async () => {
    await open();
    await press(radio("A plugin picks"));
    let plan = (await draft()).steps.plan;
    expect(plan).toMatchObject({ choose: "lua:" });
    expect(plan).not.toHaveProperty("use");
    await press(radio("These bots"));
    plan = (await draft()).steps.plan;
    expect(plan).toMatchObject({ use: [] });
    expect(plan).not.toHaveProperty("choose");
  });

  it("drops where a limit led along with the limit", async () => {
    await open();
    await step("fix");
    await editor.put('[data-field="step.rounds"]', "");
    const fix = (await draft()).steps.fix;
    expect(fix).not.toHaveProperty("max_rounds");
    expect(fix).not.toHaveProperty("exhausted");
  });

  it("lists only what can run before an approval, and unticking changes nothing by itself", async () => {
    const def = everyField();
    delete (def.steps.approve as { requires?: string[] }).requires;
    // A check that nothing before the decision leads to.
    def.steps.after = { type: "command", title: "After", stage: "in_flight", run: ["x"], needs_approval: false, on: {} };
    expect(stepsBefore(def, "approve")).not.toContain("after");
    expect(evidenceBefore(def, "approve")).toEqual(["check", "review"]);
    await open(def);
    await step("approve");
    const all = editor.field<HTMLInputElement>("step.requires.all");
    await press(all);
    expect((await draft()).steps.approve).toMatchObject({ requires: ["check", "review"] });
    await step("approve");
    const boxes = [...editor.host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]')];
    expect(boxes.map((b) => b.parentElement!.textContent)).toEqual([expect.any(String), "Check", "Review"]);
    await press(boxes[1]);
    expect((await draft()).steps.approve).toMatchObject({ requires: ["review"] });
    await step("approve");
    await press(editor.field("step.requires.all"));
    expect((await draft()).steps.approve).not.toHaveProperty("requires");
  });

  it("keeps an argument exactly as typed", async () => {
    await open();
    await step("check");
    await editor.put('textarea[aria-label="Argument 2"]', "  T=a  b\t ");
    expect((await draft()).steps.check).toMatchObject({ run: ["make", "check", "  T=a  b\t "] });
  });

  it("says what is changed in the JSON view", async () => {
    await open();
    await editor.click("workflow.settings");
    expect(editor.$('[data-testid="step-editor"]')!.textContent).toContain("changed in the JSON view");
  });
});

describe("focus after what had it is gone", () => {
  it.each([
    ["plan", "step.bot.remove"],
    ["approve", "step.on.request_changes.remove"],
  ])("stays in the panel (%s, %s)", async (id, control) => {
    await open();
    await step(id);
    await use(control);
    expect(focused()).toBe("panel.heading");
  });

  it("stays in the panel after the last argument goes", async () => {
    await open();
    await step("check");
    const remove = [...editor.host.querySelectorAll<HTMLButtonElement>('button[aria-label^="Remove"]')].at(-1)!;
    remove.focus();
    await press(remove);
    expect(focused()).toBe("panel.heading");
  });

  it("goes back to the text after discarding what was typed", async () => {
    await open();
    await press(radio("JSON"));
    await editor.put('[data-field="workflow.json"]', "{");
    await use("workflow.json.discard");
    expect(focused()).toBe("workflow.json");
  });
});

describe("problems and the text on screen", () => {
  it("shows only the syntax error while the text cannot be read", async () => {
    mocks.validateWorkflowDefinition.mockResolvedValue([{ code: "no_agents", step: "plan" }]);
    await open();
    await press(radio("JSON"));
    expect(editor.host.querySelectorAll('[data-field="problem"]')).toHaveLength(1);
    await editor.put('[data-field="workflow.json"]', "{");
    expect(editor.host.querySelectorAll('[data-field="problem"]')).toHaveLength(0);
    expect(editor.$('[role="status"]')!.textContent).toBe("1 thing to fix before you can save");
  });

  it("drops what was said of the text before this one", async () => {
    mocks.validateWorkflowDefinition.mockResolvedValue([{ code: "no_agents", step: "plan" }]);
    await open();
    await press(radio("JSON"));
    const text = editor.field<HTMLTextAreaElement>("workflow.json").value;
    await editor.put('[data-field="workflow.json"]', text.replace('"Build"', '"Built"'));
    expect(editor.host.querySelectorAll('[data-field="problem"]')).toHaveLength(0);
  });

  it("leaves Tauri's names out of the detail", async () => {
    mocks.validateWorkflowDefinition.mockRejectedValue(
      "invalid args `definition` for command `validate_workflow_definition`: unknown field `extra`",
    );
    await open();
    const problem = editor.field("problem").textContent!;
    expect(problem).toContain("unknown field `extra`");
    expect(problem).not.toContain("invalid args");
  });
});

describe("one switch for map, list and JSON", () => {
  it("shows each, and comes back from JSON to the last of the others", async () => {
    await open();
    expect([...editor.host.querySelectorAll('[role="radio"]')].filter((r) => r.textContent === "Map")).toHaveLength(1);
    await press(radio("List"));
    expect(editor.$("svg path[data-line]")).toBeNull();
    await press(radio("JSON"));
    await editor.click("workflow.settings");
    expect(radio("List").getAttribute("aria-checked")).toBe("true");
  });

  it("offers only the list where the map does not fit", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(200);
    await open();
    expect(radio("Map").disabled).toBe(true);
    expect(radio("List").getAttribute("aria-checked")).toBe("true");
  });
});

describe("the map and its lines", () => {
  it("adds a step on a line", async () => {
    await open();
    await editor.click("step.add");
    await editor.click("step.add.gate");
    const def = await draft();
    expect(def.steps.plan).toMatchObject({ on: { ready: "gate_step" } });
    expect(def.steps.gate_step).toMatchObject({ on: { approve: "build" } });
  });

  it("says which results a shared line carries, and moves only the chosen one", async () => {
    const def = everyField();
    def.steps.review = { ...def.steps.review, on: { clean: "approve", blocking: "approve" } } as typeof def.steps.review;
    await open(def);
    const shared = [...editor.host.querySelectorAll<HTMLButtonElement>('[data-field="step.add"]')].find((b) =>
      b.getAttribute("aria-label")!.includes("choose which of"),
    )!;
    expect(shared.getAttribute("aria-label")).toBe(
      "Add a step after Review: choose which of Clean, Problems goes through it",
    );
    await press(shared);
    const items = () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')];
    await press(items().find((i) => i.textContent === "Problems")!);
    await editor.click("step.add.gate");
    expect((await draft()).steps.review).toMatchObject({ on: { clean: "approve", blocking: "gate_step" } });
  });
});

describe("a part that cannot be drawn", () => {
  it("keeps the draft and offers the JSON view", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    await open();
    await editor.put('[data-field="step.title"]', "Kept");
    broken.map = true;
    await editor.put('[data-field="step.title"]', "Kept too");
    expect(editor.$('[data-testid="editor-failed"]')).toBeTruthy();
    await editor.click("editor.failed.json");
    expect(editor.field<HTMLTextAreaElement>("workflow.json").value).toContain("Kept too");
  });
});

describe("beside the map, and elsewhere", () => {
  it("puts the panel beside the map only where both fit", async () => {
    const width = vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(2000);
    await open();
    expect(editor.$('[data-testid="step-dock"]')).toBeNull();
    await editor.unmount();
    width.mockReturnValue(500);
    await open();
    expect(editor.$('[data-testid="step-dock"]')).toBeTruthy();
  });

  it("opens the chat for Ask Claudette", async () => {
    const chat = vi.fn();
    useAppStore.setState({ openClaudetteChatDrawer: chat });
    await open();
    await editor.click("workflow.chat");
    expect(chat).toHaveBeenCalledOnce();
  });

  it("counts a change made before it opened as unsaved", async () => {
    await open(everyField(), { changed: true });
    await editor.click("workflow.cancel");
    expect(editor.onCancel).not.toHaveBeenCalled();
    expect(editor.$('[data-field="leave.discard"]')).toBeTruthy();
  });
});
