// @vitest-environment happy-dom
import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  BundleImportPreview,
  BundleImportResult,
  FactoryBlueprint,
  FactoryBlueprintTask,
} from "../../../types/bundle";
import type { CreateFactoryInput } from "../../../types/factory";
import type { Repository } from "../../../types/repository";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  previewClaudetteBundleImport: vi.fn<() => Promise<BundleImportPreview>>(),
  applyClaudetteBundleImport: vi.fn<() => Promise<BundleImportResult>>(),
  getRecipeForNewFactory: vi.fn(),
  validateFactoryRecipe: vi.fn(async (): Promise<unknown[]> => []),
  checkFactoryRecipePrompts: vi.fn(async () => []),
  validateFactorySetup: vi.fn(async () => []),
  factorySetupEstimate: vi.fn(async () => null),
  createFactory: vi.fn(async (): Promise<unknown> => {
    throw new Error("stop here");
  }),
}));

vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import { useAppStore } from "../../../stores/useAppStore";
import { fixtureRecipe } from "../../factory/recipe/recipeFixture";
import { SetupFactorySheet } from "../../modals/SetupFactorySheet";
import { pressNext, settleSheet } from "../../modals/setupSheetTestKit";
import { BundleImportModal } from "./BundleImportModal";
import { clickField, makePreview, makeResult, previewBundle, wait } from "./bundleTestKit";

const RECIPE = { roles: [], guidance: "" };

function makeTask(over: Partial<FactoryBlueprintTask> = {}): FactoryBlueprintTask {
  return {
    title: "Audit tokens",
    spec: "Check edge cases",
    risk: "risky",
    hot_files: ["src/auth.rs"],
    acceptance: ["Tests pass"],
    ...over,
  };
}

function makeBlueprint(over: Partial<FactoryBlueprint> = {}): FactoryBlueprint {
  return {
    name: "Auth migration",
    goal: "Migrate tokens",
    delivery_mode: "per_task_pr",
    max_workers: 2,
    permissions: {
      push_branches: true,
      open_prs: false,
      mark_ready: false,
      merge_after_approval: false,
    },
    recipe: RECIPE,
    tasks: [makeTask()],
    ...over,
  };
}

/** `value` without `key`, as Rust writes it when the list is empty. */
function without<T extends object>(value: T, key: keyof T): T {
  const copy = { ...value };
  delete copy[key];
  return copy;
}

let host: HTMLDivElement;
let root: Root;

/** Import `blueprint` and open it in the real setup sheet. */
async function openInSetup(blueprint: FactoryBlueprint) {
  const factory = {
    name: blueprint.name,
    goal: blueprint.goal,
    task_count: blueprint.tasks?.length ?? 0,
    has_workflow_lua: false,
    elevated_permissions: [],
    issues: [],
    blueprint,
  };
  mocks.previewClaudetteBundleImport.mockResolvedValue(makePreview({ factories: [factory] }));
  mocks.applyClaudetteBundleImport.mockResolvedValue(
    makeResult({ factory_blueprints: [blueprint] }),
  );
  await act(async () => root.render(<BundleImportModal onClose={() => {}} />));
  await previewBundle();
  await clickField("bundle-import.apply");
  await wait(10);
  await clickField("bundle-import.open-blueprint");
  await act(async () => root.render(<SetupFactorySheet />));
  await settleSheet();
}

const titles = () =>
  [...document.querySelectorAll<HTMLInputElement>("ol[aria-label] input")].map((i) => i.value);

describe("opening an imported factory blueprint", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.validateFactoryRecipe.mockResolvedValue([]);
    mocks.getRecipeForNewFactory.mockResolvedValue({
      recipe: RECIPE,
      source: "default",
      issues: [],
      max_workers: null,
    });
    useAppStore.setState({
      activeModal: null,
      modalData: {},
      repositories: [
        { id: "repo-1", name: "App", path: "/tmp/app", remote_connection_id: null } as Repository,
      ],
      workspaces: [],
      selectedWorkspaceId: null,
      sessionsByWorkspace: {},
    });
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
  });

  it.each<[string, FactoryBlueprint, string[]]>([
    ["dependencies", makeBlueprint(), ["Audit tokens"]],
    ["hot files", makeBlueprint({ tasks: [without(makeTask(), "hot_files")] }), ["Audit tokens"]],
    ["acceptance", makeBlueprint({ tasks: [without(makeTask(), "acceptance")] }), ["Audit tokens"]],
    ["tasks", without(makeBlueprint(), "tasks"), []],
  ])("shows the setup sheet when the file leaves out %s", async (_list, blueprint, expected) => {
    await openInSetup(blueprint);
    expect(document.querySelector<HTMLInputElement>("#factory-name")!.value).toBe("Auth migration");
    await pressNext();
    expect(titles()).toEqual(expected);
  });

  it("does not block a blueprint whose roles are no longer the ones its Lua policy sets", async () => {
    mocks.validateFactoryRecipe.mockImplementation((async (_recipe: unknown, scriptEdited: boolean) => [
      { issue: "workflow_lua_unused", fields: ["roles"], script_edited: scriptEdited },
    ]) as never);
    const recipe = { ...fixtureRecipe, workflow_lua: "return { roles = {} }" };
    await openInSetup(makeBlueprint({ recipe }));
    await pressNext();
    await pressNext();
    await wait(400);
    await pressNext();
    expect(mocks.createFactory).toHaveBeenCalledTimes(1);
  });

  it("creates the factory with the blueprint's whole plan", async () => {
    await openInSetup(
      makeBlueprint({
        recipe: fixtureRecipe,
        tasks: [
          makeTask({ title: "First", review_role: "not-in-the-recipe" }),
          makeTask({
            title: "Second",
            depends_on: [0],
            out_of_scope: "The login page",
            implement_role: "implement",
            review_role: "review",
          }),
        ],
      }),
    );
    await pressNext();
    await pressNext();
    await wait(400);
    await pressNext();
    expect(mocks.createFactory).toHaveBeenCalledTimes(1);
    const input = (mocks.createFactory.mock.calls as unknown as [CreateFactoryInput][])[0][0];
    expect(input.tasks).toEqual([
      {
        factory_id: "",
        title: "First",
        spec: "Check edge cases",
        acceptance: ["Tests pass"],
        out_of_scope: "",
        risk: "risky",
        depends_on: [],
        hot_files: ["src/auth.rs"],
      },
      expect.objectContaining({
        title: "Second",
        depends_on_index: [0],
        out_of_scope: "The login page",
        implement_role: "implement",
        review_role: "review",
      }),
    ]);
  });
});
