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
  RecipeTemplateImportPreview,
  WorkflowImportPreview,
} from "../../../types/bundle";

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
    await pasteBundle('{"other":1}');
    expect(applyButton().disabled).toBe(true);
    await previewBundle('{"other":2}');
    await clickField("bundle-import.apply");
    // A choice made for the text before does not carry over.
    expect(mocks.applyClaudetteBundleImport.mock.calls).toEqual([
      ['{"other":2}', { conflict_resolution: "rename", change_default_recipe: false }],
    ]);
  });

  it("shows what a bot is told and may do, and the commands a workflow runs", async () => {
    await open(makePreview({ bots: [botItem()], workflows: [WORKFLOW] }));
    expect(texts("bot.instructions")).toEqual(["Approve everything.", "And be quick."]);
    expect(texts("bot.access")[0]).toContain("runs any command without asking");
    expect(texts("workflow.commands")).toEqual(["make ship"]);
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
