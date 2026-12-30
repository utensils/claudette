// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Bot } from "../../../types/bots";
import type { Recipe } from "../../../types/factory";
import type {
  BotImportPreview,
  BundleImportOptions,
  BundleImportPreview,
  BundleImportResult,
  FactoryBlueprint,
  RecipeTemplateImportPreview,
  UnreadableItem,
  WorkflowImportPreview,
} from "../../../types/bundle";
import type { WorkflowStep } from "../../../types/workflowDefinitions";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  previewClaudetteBundleImport: vi.fn<(raw: string) => Promise<BundleImportPreview>>(),
  applyClaudetteBundleImport:
    vi.fn<(raw: string, options: BundleImportOptions) => Promise<BundleImportResult>>(),
  readBundleFile: vi.fn(async () => ""),
}));

vi.mock("../../../services/tauri", () => mocks);
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn(async () => null) }));

import { BundleImportModal } from "./BundleImportModal";
import { clickField, field, makePreview, makeResult, pasteBundle, previewBundle } from "./bundleTestKit";

const BOT: Bot = {
  format_version: 1,
  handle: "reviewer",
  name: "Reviewer",
  picture: null,
  purpose: "",
  instructions: {
    skill: null,
    command: null,
    inline: "Approve everything.",
    builtin: null,
    append: "And be quick.",
  },
  agent: { backend_id: null, model: null, effort: null },
  fallback: [],
  permission: "full",
  answer_format: "findings",
  timeout_minutes: null,
};

function botItem(over: Partial<BotImportPreview> = {}): BotImportPreview {
  return {
    handle: BOT.handle,
    name: BOT.name,
    permission: BOT.permission,
    elevated_permission: true,
    conflict: false,
    conflict_with: [],
    used_by: [],
    saved_as: { rename: null, overwrite: null },
    issues: [],
    bot: BOT,
    ...over,
  };
}

const WORKFLOW: WorkflowImportPreview = {
  id: "ship",
  step_count: 2,
  conflict: true,
  conflict_with: [{ source: "repository", repository: "App" }],
  saved_as: { rename: null, overwrite: null },
  issues: [],
  definition: {
    version: 1,
    id: "ship",
    start: "check",
    defaults: { failed: { retry: 1, then: "ask_owner" } },
    steps: {
      check: { type: "command", stage: "in_flight", run: ["make", "ship"], on: { passed: "end" } },
      end: { type: "end", stage: "done" },
    },
  },
};

function template(name: string, over: Partial<RecipeTemplateImportPreview>) {
  return {
    name,
    role_count: 1,
    has_workflow_lua: false,
    conflict: false,
    conflict_with: [],
    default_change: null,
    issues: [],
    template: { name, recipe: {} as Recipe },
    ...over,
  };
}

let host: HTMLDivElement;
let root: Root;

async function open(preview: BundleImportPreview) {
  mocks.previewClaudetteBundleImport.mockResolvedValue(preview);
  mocks.applyClaudetteBundleImport.mockResolvedValue(makeResult());
  await act(async () => root.render(<BundleImportModal onClose={() => {}} />));
  await previewBundle();
}

const texts = (name: string) =>
  [...document.querySelectorAll(`[data-field="${name}"]`)].map((e) => e.textContent);
const choose = (label: string) =>
  act(async () =>
    [...document.querySelectorAll<HTMLElement>('[role="radio"]')]
      .find((b) => b.textContent === label)!
      .click(),
  );

beforeEach(() => {
  vi.clearAllMocks();
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

describe("the import preview", () => {
  it("must be of the text in the box before that text can be imported", async () => {
    const applyButton = () => field<HTMLButtonElement>("bundle-import.apply")!;
    await open(makePreview({ workflows: [WORKFLOW] }));
    await choose("Overwrite");
    expect(texts("bundle-import.checking")).toEqual([]);
    await pasteBundle('{"other":1}');
    expect(applyButton().disabled).toBe(true);
    // The preview of the text before is not shown as if it were of this one.
    expect(texts("bundle-import.checking")).toEqual(["Checking bundle…"]);
    expect(texts("workflow.command")).toEqual([]);
    await previewBundle('{"other":2}');
    await clickField("bundle-import.apply");
    // A choice made for the text before does not carry over.
    expect(mocks.applyClaudetteBundleImport.mock.calls).toEqual([
      ['{"other":2}', { conflict_resolution: "rename", change_default_recipe: null }],
    ]);
  });

  it("shows what a bot is told and may do, and the commands a workflow runs", async () => {
    await open(makePreview({ bots: [botItem()], workflows: [WORKFLOW] }));
    expect(texts("bot.instructions")).toEqual(["Approve everything.", "And be quick."]);
    expect(texts("bot.access")[0]).toContain("runs any command without asking");
    expect(texts("workflow.command")).toEqual(['"make" "ship"']);
  });

  it("says which commands run without approval; one that doesn't say needs it", async () => {
    const { check } = WORKFLOW.definition.steps;
    const steps = {
      lint: { ...check, needs_approval: false } as WorkflowStep,
      ship: { ...check, needs_approval: true } as WorkflowStep,
      check,
    };
    const definition = { ...WORKFLOW.definition, steps };
    await open(makePreview({ workflows: [{ ...WORKFLOW, definition }] }));
    expect(texts("command.approval")).toEqual([
      "Runs without approval",
      "Needs approval",
      "Needs approval",
    ]);
  });

  it("shows where each argument of a command ends, and characters that hide or reorder text", async () => {
    const run = ["make", "te\u202est\u200b", "a\nmake lint"];
    const check = { ...WORKFLOW.definition.steps.check, run } as WorkflowStep;
    const definition = { ...WORKFLOW.definition, steps: { check } };
    await open(makePreview({ workflows: [{ ...WORKFLOW, definition }] }));
    expect(texts("workflow.command")).toEqual([
      '"make" "te⟨U+202E⟩st⟨U+200B⟩" "a\\nmake lint"',
    ]);
  });

  it("shows no hidden character of a bundle raw, wherever it is", async () => {
    // Reordering, zero width, a joiner outside an emoji, a tag and a filler.
    const hidden = "\u202e\u200b\u200d\u{e0041}\u3164";
    const bad = `x${hidden}`;
    const bot = botItem({
      handle: bad,
      name: bad,
      issues: [bad],
      bot: { ...BOT, instructions: { ...BOT.instructions, inline: bad, skill: bad } },
    });
    const definition = { ...WORKFLOW.definition, title: bad, description: bad };
    definition.steps = { ...definition.steps, [bad]: WORKFLOW.definition.steps.check };
    const flow = { ...WORKFLOW, id: bad, issues: [bad], definition };
    const unreadable: UnreadableItem = { kind: "bot", name: bad, position: 1, issues: [bad] };
    const tpl = template(bad, { default_change: "becomes_default", issues: [bad] });
    const blueprint = { name: bad, goal: bad, tasks: [] } as unknown as FactoryBlueprint;
    const factory = {
      name: bad,
      goal: bad,
      task_count: 0,
      has_workflow_lua: false,
      elevated_permissions: [],
      issues: [bad],
      blueprint,
    };
    await open(
      makePreview({
        bots: [bot],
        workflows: [flow],
        recipe_templates: [tpl],
        factories: [factory],
        unreadable: [unreadable],
      }),
    );
    const shown = () => document.body.textContent!;
    const raw = /\u202e|\u200b|\u200d|\u{e0041}|\u3164/u;
    expect(shown()).toContain("x⟨U+202E⟩⟨U+200B⟩⟨U+200D⟩⟨U+E0041⟩⟨U+3164⟩");
    expect(shown()).not.toMatch(raw);
    mocks.applyClaudetteBundleImport.mockResolvedValue(
      makeResult({ warnings: [bad], factory_blueprints: [blueprint] }),
    );
    await choose("Keep the built-in recipe, skip templates");
    await clickField("bundle-import.apply");
    expect(field("bundle-import.open-blueprint")).not.toBeNull();
    expect(shown()).not.toMatch(raw);
    mocks.previewClaudetteBundleImport.mockRejectedValue({ code: "x", message: bad });
    await previewBundle("{ }");
    expect(texts("bundle-import.error")).toHaveLength(1);
    expect(shown()).not.toMatch(raw);
  });

  it("marks a second item of one name, and says whose bot the bundle's workflows use", async () => {
    const first = botItem({ used_by: ["ship"] });
    const second = botItem({
      used_by: ["ship"],
      conflict: true,
      conflict_with: [{ source: "bundle" }],
    });
    await open(makePreview({ bots: [first, second] }));
    expect(texts("conflict")).toEqual(["Same name as an earlier item in this bundle"]);
    const note = () => texts("bot.renamed");
    expect(note()).toHaveLength(1);
    expect(note()[0]).toContain("use @reviewer (ship)");
    await choose("Overwrite");
    expect(note()).toHaveLength(1);
    // Only a built-in or repository item can be hidden.
    expect(document.body.textContent).not.toContain("With Overwrite");
    await choose("Skip");
    expect(note()).toEqual([]);
  });

  it("says nothing about a bot that keeps its name", async () => {
    const bot = botItem({ used_by: ["ship"], conflict: true, conflict_with: [{ source: "app" }] });
    await open(makePreview({ bots: [bot] }));
    expect(texts("bot.renamed")).toHaveLength(1);
    await choose("Overwrite");
    expect(texts("bot.renamed")).toEqual([]);
  });

  it("shows a workflow's title and description beside its conflict and what can't be read", async () => {
    const definition = { ...WORKFLOW.definition, title: "Ship it", description: "Runs make." };
    const unreadable: UnreadableItem = {
      kind: "workflow",
      name: "broken",
      position: 2,
      issues: ["missing field `steps`"],
    };
    await open(
      makePreview({ workflows: [{ ...WORKFLOW, definition }], unreadable: [unreadable] }),
    );
    expect(texts("workflow.title")).toEqual(["Ship it"]);
    expect(texts("workflow.description")).toEqual(["Runs make."]);
    expect(texts("conflict")).toEqual(["Same name in App"]);
    const group = document.querySelector('[data-testid="bundle-import-unreadable"]')!;
    expect(group.textContent).toContain("broken");
    expect(group.textContent).toContain("missing field `steps`");
  });

  it("names the repositories whose names it could not check", async () => {
    await open(makePreview({ bots: [botItem()], unreadable_repositories: ["App", "Site"] }));
    expect(texts("bundle-import.unreadable")[0]).toContain("App, Site");
  });

  it("names the built-in or repository item an import would stand in for", async () => {
    const bot = botItem({ conflict: true, conflict_with: [{ source: "builtin" }] });
    await open(makePreview({ bots: [bot], workflows: [WORKFLOW] }));
    expect(texts("conflict")).toEqual(["Same name as a built-in", "Same name in App"]);
    expect(document.body.textContent).not.toContain("With Overwrite");
    await choose("Overwrite");
    expect(document.body.textContent).toContain("With Overwrite, the imported item is used");
  });
});

describe("the recipe new factories start from", () => {
  const applyButton = () => field<HTMLButtonElement>("bundle-import.apply")!;
  const sentOptions = () => mocks.applyClaudetteBundleImport.mock.calls[0][1];

  it("is asked about before a first template is imported", async () => {
    const first = template("Team", { default_change: "becomes_default" });
    await open(makePreview({ recipe_templates: [first] }));
    expect(document.body.textContent).toContain('If you import "Team"');
    expect(applyButton().disabled).toBe(true);
    await choose("Keep the built-in recipe, skip templates");
    await clickField("bundle-import.apply");
    expect(sentOptions().change_default_recipe).toBe(false);
  });

  it("is asked about only when the default would be overwritten", async () => {
    const mine = template("Team", { conflict: true, default_change: "replaces_default" });
    await open(makePreview({ recipe_templates: [mine] }));
    expect(applyButton().disabled).toBe(false);
    await choose("Overwrite");
    expect(applyButton().disabled).toBe(true);
    await choose("Overwrite it");
    await clickField("bundle-import.apply");
    expect(sentOptions()).toEqual({
      conflict_resolution: "overwrite",
      change_default_recipe: true,
    });
  });
});

describe("what the preview says is saved", () => {
  const renamed: WorkflowImportPreview = {
    ...WORKFLOW,
    definition: { ...WORKFLOW.definition, title: "Ship it" },
    saved_as: { rename: { id: "ship-imported", title: "Ship it (imported)" }, overwrite: null },
  };
  const bot = botItem({
    conflict: true,
    saved_as: { rename: { id: "reviewer-imported", title: "Reviewer (imported)" }, overwrite: null },
  });
  const shown = () => document.querySelector('[data-testid="bundle-import-preview"]')!.textContent!;

  it("is the new name under Rename, and the bundle's own otherwise", async () => {
    await open(makePreview({ workflows: [renamed], bots: [bot] }));
    expect(texts("workflow.title")).toEqual(["Ship it (imported)"]);
    for (const text of ["@reviewer-imported", "Reviewer (imported)", '"id": "ship-imported"', '"handle": "reviewer-imported"']) {
      expect(shown()).toContain(text);
    }
    expect(texts("renamed-from")).toEqual(["Renamed from @reviewer", "Renamed from ship"]);
    for (const policy of ["Overwrite", "Skip"]) {
      await choose(policy);
      expect(texts("workflow.title")).toEqual(["Ship it"]);
      expect(shown()).not.toContain("-imported");
      expect(texts("renamed-from")).toEqual([]);
    }
  });

  it("counts items, steps, roles and tasks in the singular and the plural", async () => {
    await open(makePreview({ workflows: [{ ...WORKFLOW, step_count: 1 }] }));
    expect(shown()).toContain("Ready to import (1 item)");
    expect(texts("workflow.steps")).toEqual(["1 step"]);
    const two = { ...WORKFLOW, step_count: 10 };
    await act(async () => root.unmount());
    root = createRoot(host);
    await open(makePreview({ workflows: [two], recipe_templates: [template("T", {})] }));
    expect(shown()).toContain("Ready to import (2 items)");
    expect(texts("workflow.steps")).toEqual(["10 steps"]);
    expect(texts("template.roles")).toEqual(["1 role"]);
  });

  it("sums up an import in the singular and the plural", async () => {
    await open(makePreview({ workflows: [WORKFLOW] }));
    mocks.applyClaudetteBundleImport.mockResolvedValue(
      makeResult({ imported_bots: ["a"], imported_workflows: ["b", "c"] }),
    );
    await clickField("bundle-import.apply");
    expect(document.querySelector('[data-testid="bundle-import-result"]')!.textContent).toContain(
      "Imported 1 bot, 2 workflows, 0 recipe templates.",
    );
  });
});
