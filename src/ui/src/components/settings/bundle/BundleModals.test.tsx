// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAppStore } from "../../../stores/useAppStore";
import type { ListedBot } from "../../../types/bots";
import type {
  BundleImportOptions,
  BundleImportPreview,
  BundleImportResult,
  ExportSelection,
  FactoryBlueprint,
} from "../../../types/bundle";
import type { Factory, Recipe } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import type { Repository } from "../../../types/repository";
import type { ListedWorkflow } from "../../../types/workflowDefinitions";
import { makeFactory } from "../../factory/testFixtures";
import { fakeValidate, makeRecipe } from "../../factory/recipe/recipeTestKit";
import { newBot } from "../bots/botModel";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  previewClaudetteBundleImport: vi.fn<(rawJson: string) => Promise<BundleImportPreview>>(),
  applyClaudetteBundleImport:
    vi.fn<(rawJson: string, options?: BundleImportOptions) => Promise<BundleImportResult>>(),
  exportClaudetteBundle: vi.fn<(selection: ExportSelection) => Promise<string>>(),
  readBundleFile: vi.fn(async () => ""),
  writeBundleFile: vi.fn(async () => undefined),
  listBots: vi.fn<() => Promise<{ bots: ListedBot[]; repository_problem: string | null }>>(),
  listWorkflowDefinitions: vi.fn<() => Promise<{ workflows: ListedWorkflow[] }>>(),
  listFactoryRecipeTemplates: vi.fn<() => Promise<RecipeTemplate[]>>(),
  listFactories: vi.fn<() => Promise<Factory[]>>(),
  getRecipeForNewFactory: vi.fn(),
  createFactory: vi.fn(),
  validateFactoryRecipe: vi.fn(),
  validateFactorySetup: vi.fn(),
  factorySetupEstimate: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  loadInitialData: vi.fn(),
  getFactory: vi.fn(),
  listFactoryTasks: vi.fn(),
  listFactoryRuns: vi.fn(),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(async () => null),
  save: vi.fn(async () => null),
}));
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  writeText: vi.fn(async () => undefined),
}));

import { SetupFactorySheet } from "../../modals/SetupFactorySheet";
import { pressNext, settleSheet, toGuardrails } from "../../modals/setupSheetTestKit";
import { BundleExportModal } from "./BundleExportModal";
import { BundleImportModal } from "./BundleImportModal";

async function flush(ms = 260) {
  await act(async () => {
    await new Promise((r) => setTimeout(r, ms));
  });
}

function setTextarea(textarea: HTMLTextAreaElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
  setter?.call(textarea, value);
  textarea.dispatchEvent(new Event("input", { bubbles: true }));
}

function baseBlueprint(over: Partial<FactoryBlueprint> = {}): FactoryBlueprint {
  return {
    name: "Auth Migration",
    goal: "Migrate tokens",
    delivery_mode: "per_task_pr",
    max_workers: 2,
    budget_usd: 10,
    permissions: {
      push_branches: true,
      open_prs: false,
      mark_ready: false,
      merge_after_approval: false,
    },
    recipe: makeRecipe(),
    tasks: [
      {
        title: "Audit tokens",
        spec: "Check edge cases",
        risk: "risky",
        hot_files: ["src/auth.rs"],
        acceptance: ["Tests pass"],
      },
    ],
    ...over,
  };
}

describe("BundleImportModal", () => {
  let host: HTMLDivElement;

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
    mocks.getRecipeForNewFactory.mockResolvedValue({
      recipe: makeRecipe(),
      source: "default",
      issues: [],
      max_workers: 3,
    });
    mocks.validateFactorySetup.mockResolvedValue([]);
    mocks.factorySetupEstimate.mockResolvedValue(null);
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe) => fakeValidate(r));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.loadInitialData.mockResolvedValue({ workspaces: [] });
    mocks.getFactory.mockResolvedValue(makeFactory("f1"));
    mocks.listFactoryTasks.mockResolvedValue([]);
    mocks.listFactoryRuns.mockResolvedValue([]);
    mocks.createFactory.mockResolvedValue(makeFactory("f1"));

    useAppStore.setState({
      activeModal: null,
      modalData: {},
      settingsOpen: true,
      repositories: [
        {
          id: "repo-1",
          name: "Claudette",
          path: "/tmp/repo-1",
          remote_connection_id: null,
        } as Repository,
      ],
      workspaces: [],
      factories: [],
      tasksByFactory: {},
      runsByFactory: {},
      agentBackends: [],
    });
  });

  afterEach(() => {
    host.remove();
  });

  it("opens imported blueprints in the real SetupFactorySheet even when Rust omits empty lists", async () => {
    const cases: { label: string; blueprint: FactoryBlueprint }[] = [
      {
        label: "missing tasks list",
        blueprint: (() => {
          const bp = baseBlueprint();
          delete bp.tasks;
          return bp;
        })(),
      },
      {
        label: "missing hot_files list",
        blueprint: baseBlueprint({
          tasks: [{ title: "No hot files", spec: "s", risk: "routine", acceptance: ["ok"], depends_on: [] }],
        }),
      },
      {
        label: "missing acceptance list",
        blueprint: baseBlueprint({
          tasks: [{ title: "No acceptance", spec: "s", risk: "routine", hot_files: ["a.rs"], depends_on: [] }],
        }),
      },
      {
        label: "missing depends_on list",
        blueprint: baseBlueprint({
          tasks: [{ title: "No deps", spec: "s", risk: "routine", hot_files: ["a.rs"], acceptance: ["ok"] }],
        }),
      },
    ];

    for (const { label, blueprint } of cases) {
      mocks.previewClaudetteBundleImport.mockResolvedValue({
        bots: [],
        workflows: [],
        recipe_templates: [],
        factories: [
          {
            name: blueprint.name,
            goal: blueprint.goal,
            task_count: blueprint.tasks?.length ?? 0,
            has_workflow_lua: false,
            elevated_permissions: ["push_branches"],
            issues: [],
            blueprint,
          },
        ],
        total_items: 1,
        unreadable: [],
        has_errors: false,
      });
      mocks.applyClaudetteBundleImport.mockResolvedValue({
        imported_bots: [],
        skipped_bots: [],
        imported_workflows: [],
        skipped_workflows: [],
        imported_recipe_templates: [],
        skipped_recipe_templates: [],
        factory_blueprints: [blueprint],
        warnings: [],
      });

      const onClose = vi.fn();
      const root = createRoot(host);
      await act(async () => {
        root.render(<BundleImportModal onClose={onClose} />);
      });

      const textarea = document.body.querySelector<HTMLTextAreaElement>(
        '[data-field="bundle-import.json"]',
      )!;
      await act(async () => {
        setTextarea(textarea, `{"case":"${label}"}`);
      });
      await flush();

      await act(async () => {
        document.body
          .querySelector<HTMLButtonElement>('[data-field="bundle-import.apply"]')
          ?.click();
      });
      await flush(30);

      await act(async () => {
        document.body
          .querySelector<HTMLButtonElement>('[data-field="bundle-import.open-blueprint"]')
          ?.click();
      });

      expect(useAppStore.getState().activeModal, label).toBe("createFactory");

      // Render the real SetupFactorySheet against modalData populated by BundleImportModal.
      try {
        await act(async () => {
          root.render(<SetupFactorySheet />);
        });
        await flush(350);

        expect(
          (document.getElementById("factory-name") as HTMLInputElement | null)?.value,
          label,
        ).toBe("Auth Migration");

        // Advance to Plan step and verify task rows rendered without throwing.
        await pressNext();
        await flush(60);
        if (blueprint.tasks && blueprint.tasks.length > 0) {
          const inputs = [...document.querySelectorAll<HTMLInputElement>("ol input")];
          expect(inputs.map((i) => i.value), label).toEqual(blueprint.tasks.map((t) => t.title));
        }
      } finally {
        await act(async () => {
          root.unmount();
        });
        useAppStore.setState({ activeModal: null, modalData: {}, settingsOpen: true });
      }
    }
  });

  it("preserves blueprint dependencies, out_of_scope, and role pins into createFactory", async () => {
    const blueprint = baseBlueprint({
      tasks: [
        {
          title: "Design schema",
          spec: "Write migration",
          risk: "risky",
          out_of_scope: "No UI",
          implement_role: "implement-risky",
          review_role: "review",
        },
        {
          title: "Build API",
          spec: "Wire endpoints",
          risk: "routine",
          depends_on: [0],
          out_of_scope: "No mobile",
        },
      ],
    });
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [],
      workflows: [],
      recipe_templates: [],
      factories: [
        {
          name: blueprint.name,
          goal: blueprint.goal,
          task_count: 2,
          has_workflow_lua: false,
          elevated_permissions: ["push_branches"],
          issues: [],
          blueprint,
        },
      ],
      total_items: 1,
      unreadable: [],
      has_errors: false,
    });
    mocks.applyClaudetteBundleImport.mockResolvedValue({
      imported_bots: [],
      skipped_bots: [],
      imported_workflows: [],
      skipped_workflows: [],
      imported_recipe_templates: [],
      skipped_recipe_templates: [],
      factory_blueprints: [blueprint],
      warnings: [],
    });

    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    )!;
    await act(async () => {
      setTextarea(textarea, '{"schema":"claudette.bundle","version":1,"factories":[]}');
    });
    await flush();

    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-field="bundle-import.apply"]')?.click();
    });
    await flush(30);
    await act(async () => {
      document.body
        .querySelector<HTMLButtonElement>('[data-field="bundle-import.open-blueprint"]')
        ?.click();
    });

    // Mount real SetupFactorySheet and submit.
    try {
      await act(async () => {
        root.render(<SetupFactorySheet />);
      });
      await flush(350);
      await toGuardrails();
      await flush(60);
      await act(async () => {
        document
          .querySelector("form")
          ?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
      });
      await flush(60);
      await settleSheet();

      expect(mocks.createFactory).toHaveBeenCalledTimes(1);
      const payload = mocks.createFactory.mock.calls[0][0];
      expect(payload.tasks).toEqual([
        expect.objectContaining({
          title: "Design schema",
          out_of_scope: "No UI",
          implement_role: "implement-risky",
          review_role: "review",
        }),
        expect.objectContaining({
          title: "Build API",
          depends_on_index: [0],
          out_of_scope: "No mobile",
        }),
      ]);
    } finally {
      await act(async () => {
        root.unmount();
      });
    }
  });

  it("shows bot instructions, permission level, workflow commands, and built-in/repo conflicts", async () => {
    const bot = {
      ...newBot(),
      handle: "reviewer",
      name: "Custom Reviewer",
      permission: "standard" as const,
      instructions: {
        inline: "Inspect every SQL query for injection.",
        skill: null,
        command: null,
        builtin: null,
        append: null,
      },
    };
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [
        {
          handle: bot.handle,
          name: bot.name,
          permission: bot.permission,
          elevated_permission: true,
          conflict: true,
          conflicts: [{ kind: "builtin" }],
          issues: [],
          bot,
        },
      ],
      workflows: [
        {
          id: "repo-flow",
          step_count: 2,
          conflict: true,
          conflicts: [{ kind: "repository", repository_name: "my-repo" }],
          commands: [{ step: "checks", run: ["make", "check"], needs_approval: false }],
          issues: [],
          definition: {
            version: 1,
            id: "repo-flow",
            start: "checks",
            defaults: { failed: { retry: 1, then: "ask_owner" } },
            steps: {
              checks: {
                type: "command",
                stage: "in_flight",
                run: ["make", "check"],
                needs_approval: false,
                on: { passed: "done", failed: "done" },
              },
              done: { type: "end", stage: "done" },
            },
          },
        },
      ],
      recipe_templates: [],
      factories: [],
      total_items: 2,
      unreadable: [],
      has_errors: false,
    });

    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    )!;
    await act(async () => {
      setTextarea(textarea, '{"bots":[],"workflows":[]}');
    });
    await flush();

    const text = document.body.textContent ?? "";
    expect(text).toContain("Inspect every SQL query for injection.");
    expect(text).toContain("Edit files");
    expect(text).toContain("Replaces built-in");
    expect(text).toContain("Replaces my-repo item");
    expect(text).toContain("make check");
    expect(text).toContain("Runs without approval");

    await act(async () => {
      root.unmount();
    });
  });

  it("requires an explicit choice before importing a template that changes the default recipe", async () => {
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [],
      workflows: [],
      recipe_templates: [
        {
          name: "Strict Rust",
          role_count: 5,
          has_workflow_lua: false,
          conflict: false,
          issues: [],
          template: { name: "Strict Rust", recipe: makeRecipe() },
        },
      ],
      factories: [],
      total_items: 1,
      unreadable: [],
      has_errors: false,
      default_recipe_impact: { kind: "becomes_default", template_name: "Strict Rust" },
    });
    mocks.applyClaudetteBundleImport.mockResolvedValue({
      imported_bots: [],
      skipped_bots: [],
      imported_workflows: [],
      skipped_workflows: [],
      imported_recipe_templates: [],
      skipped_recipe_templates: ["Strict Rust"],
      factory_blueprints: [],
      warnings: [],
    });

    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    )!;
    await act(async () => {
      setTextarea(textarea, '{"recipe_templates":[]}');
    });
    await flush();

    const applyBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-field="bundle-import.apply"]',
    )!;
    expect(document.body.querySelector('[data-testid="bundle-default-recipe-choice"]')).toBeTruthy();
    expect(applyBtn.disabled).toBe(true);

    const keepRadio = document.body.querySelector<HTMLInputElement>(
      '[data-field="bundle-import.default-keep-current"]',
    )!;
    await act(async () => {
      keepRadio.click();
    });
    expect(applyBtn.disabled).toBe(false);

    await act(async () => {
      applyBtn.click();
    });
    await flush(30);

    expect(mocks.applyClaudetteBundleImport).toHaveBeenCalledWith('{"recipe_templates":[]}', {
      conflict_resolution: "rename",
      default_recipe_choice: "keep_current",
    });

    await act(async () => {
      root.unmount();
    });
  });

  it("blocks importing text that has not been previewed yet", async () => {
    let resolveSecond: ((value: BundleImportPreview) => void) | null = null;
    const firstJson = '{"bots":[{"handle":"safe-bot"}]}';
    const secondJson = '{"bots":[{"handle":"changed-bot"}]}';

    const makePreview = (handle: string): BundleImportPreview => ({
      bots: [
        {
          handle,
          name: handle,
          permission: "review",
          elevated_permission: false,
          conflict: false,
          conflicts: [],
          issues: [],
          bot: { ...newBot(), handle, name: handle },
        },
      ],
      workflows: [],
      recipe_templates: [],
      factories: [],
      total_items: 1,
      unreadable: [],
      has_errors: false,
    });

    mocks.previewClaudetteBundleImport.mockImplementation((raw) => {
      if (raw === firstJson) return Promise.resolve(makePreview("safe-bot"));
      return new Promise<BundleImportPreview>((resolve) => {
        resolveSecond = resolve;
      });
    });
    mocks.applyClaudetteBundleImport.mockResolvedValue({
      imported_bots: ["changed-bot"],
      skipped_bots: [],
      imported_workflows: [],
      skipped_workflows: [],
      imported_recipe_templates: [],
      skipped_recipe_templates: [],
      factory_blueprints: [],
      warnings: [],
    });

    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    )!;
    await act(async () => {
      setTextarea(textarea, firstJson);
    });
    await flush();

    const applyBtn = document.body.querySelector<HTMLButtonElement>(
      '[data-field="bundle-import.apply"]',
    )!;
    expect(applyBtn.disabled).toBe(false);

    // Edit textarea to unpreviewed text; Import must disable immediately.
    await act(async () => {
      setTextarea(textarea, secondJson);
    });
    expect(applyBtn.disabled).toBe(true);
    await act(async () => {
      applyBtn.click();
    });
    expect(mocks.applyClaudetteBundleImport).not.toHaveBeenCalled();

    // Wait for debounce to fire second preview request, still pending.
    await flush();
    expect(applyBtn.disabled).toBe(true);

    // Once preview B resolves, Import enables and sends exact previewed text B.
    await act(async () => {
      resolveSecond?.(makePreview("changed-bot"));
    });
    await flush(30);
    expect(applyBtn.disabled).toBe(false);

    await act(async () => {
      applyBtn.click();
    });
    await flush(30);
    expect(mocks.applyClaudetteBundleImport).toHaveBeenCalledWith(secondJson, {
      conflict_resolution: "rename",
      default_recipe_choice: null,
    });

    await act(async () => {
      root.unmount();
    });
  });
});

describe("BundleExportModal", () => {
  let host: HTMLDivElement;

  beforeEach(() => {
    vi.clearAllMocks();
    host = document.createElement("div");
    document.body.appendChild(host);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.listFactories.mockResolvedValue([]);
    mocks.exportClaudetteBundle.mockResolvedValue('{"schema":"claudette.bundle","version":1}');
  });

  afterEach(() => {
    host.remove();
  });

  it("keeps overridden built-in and repository rows selectable and exports the picked row", async () => {
    const appBot = { ...newBot(), handle: "reviewer", name: "App Override" };
    const builtinBot = { ...newBot(), handle: "reviewer", name: "Built-in Reviewer" };
    mocks.listBots.mockResolvedValue({
      bots: [
        {
          source: "app",
          handle: "reviewer",
          bot: appBot,
          issues: [],
          shadowed_by: null,
          unavailable: null,
          approval: "not_needed",
          access: "review",
          fingerprint: null,
        },
        {
          source: "builtin",
          handle: "reviewer",
          bot: builtinBot,
          issues: [],
          shadowed_by: "app",
          unavailable: null,
          approval: "not_needed",
          access: "review",
          fingerprint: null,
        },
      ],
      repository_problem: null,
    });
    mocks.listWorkflowDefinitions.mockResolvedValue({
      workflows: [
        {
          source: "app",
          id: "quick-review",
          definition: {
            version: 1,
            id: "quick-review",
            start: "done",
            defaults: { failed: { retry: 1, then: "ask_owner" } },
            steps: { done: { type: "end", stage: "done" } },
          },
          raw_json: null,
          issues: [],
          shadowed_by: null,
          origin_path: null,
        },
        {
          source: "repository",
          id: "quick-review",
          definition: {
            version: 1,
            id: "quick-review",
            start: "done",
            defaults: { failed: { retry: 3, then: "ask_owner" } },
            steps: { done: { type: "end", stage: "done" } },
          },
          raw_json: null,
          issues: [],
          shadowed_by: "app",
          origin_path: ".claudette/workflows/quick-review.json",
        },
      ],
    });

    const root = createRoot(host);
    await act(async () => {
      root.render(
        <BundleExportModal
          initialSelection={{
            bots: [{ handle: "reviewer", source: "builtin" }],
            workflows: [
              {
                id: "quick-review",
                source: "repository",
                origin_path: ".claudette/workflows/quick-review.json",
              },
            ],
            repository_id: "repo-1",
          }}
          onClose={vi.fn()}
        />,
      );
    });
    await flush(40);

    const appBotCheck = document.body.querySelector<HTMLInputElement>(
      '[data-export-bot="app:reviewer"] input',
    )!;
    const builtinBotCheck = document.body.querySelector<HTMLInputElement>(
      '[data-export-bot="builtin:reviewer"] input',
    )!;
    expect(appBotCheck.checked).toBe(false);
    expect(builtinBotCheck.checked).toBe(true);

    const repoWfCheck = document.body.querySelector<HTMLInputElement>(
      '[data-export-workflow="repository:quick-review:.claudette/workflows/quick-review.json"] input',
    )!;
    expect(repoWfCheck.checked).toBe(true);

    await act(async () => {
      document.body.querySelector<HTMLButtonElement>('[data-field="bundle-export.copy"]')?.click();
    });
    await flush(30);

    expect(mocks.exportClaudetteBundle).toHaveBeenCalledWith({
      bots: [{ handle: "reviewer", source: "builtin" }],
      workflows: [
        {
          id: "quick-review",
          source: "repository",
          origin_path: ".claudette/workflows/quick-review.json",
        },
      ],
      recipe_template_names: [],
      factory_ids: [],
      inline_recipe: null,
      repository_id: "repo-1",
    });

    await act(async () => {
      root.unmount();
    });
  });

  it("names what cannot be read before importing, and imports nothing when that is all", async () => {
    mocks.previewClaudetteBundleImport.mockResolvedValue({
      bots: [],
      workflows: [],
      recipe_templates: [],
      factories: [],
      unreadable: [
        { kind: "workflow", name: "newer-flow", position: 1, issues: ["unknown field `loop`"] },
        { kind: "bot", name: null, position: 2, issues: ["it is not valid"] },
      ],
      total_items: 0,
      has_errors: true,
    });
    const root = createRoot(host);
    await act(async () => {
      root.render(<BundleImportModal onClose={vi.fn()} />);
    });
    const textarea = document.body.querySelector<HTMLTextAreaElement>(
      '[data-field="bundle-import.json"]',
    );
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(
        textarea,
        "{}",
      );
      textarea?.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await flush();

    const group = document.body.querySelector('[data-testid="bundle-import-unreadable"]');
    expect(group?.textContent).toContain("will be skipped (2)");
    expect(group?.textContent).toContain("newer-flow");
    expect(group?.textContent).toContain("unknown field `loop`");
    expect(group?.textContent).toContain("Item 2");
    expect(
      document.body.querySelector<HTMLButtonElement>('[data-field="bundle-import.apply"]')?.disabled,
    ).toBe(true);
    await act(async () => {
      root.unmount();
    });
  });
});
