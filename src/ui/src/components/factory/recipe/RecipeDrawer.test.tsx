// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi, type Mock } from "vitest";

const mocks = vi.hoisted(() => ({
  validateFactoryRecipe: vi.fn(),
  checkFactoryRecipePrompts: vi.fn(),
  listFactoryBuiltinBriefs: vi.fn(),
  listSlashCommands: vi.fn(),
  previewFactoryPrompt: vi.fn(),
  listFactoryRecipeTemplates: vi.fn(),
  saveFactoryRecipeTemplate: vi.fn(),
  deleteFactoryRecipeTemplate: vi.fn(),
  getDefaultFactoryRecipe: vi.fn(),
  getRecipeForNewFactory: vi.fn(),
  updateFactorySettings: vi.fn(),
  writeText: vi.fn(),
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({ writeText: mocks.writeText }));

import { useAppStore } from "../../../stores/useAppStore";
import { hasUnsavedWork } from "../../../utils/unsavedWork";
import type { Factory, Recipe } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import { makeFactory } from "../testFixtures";
import { RecipeDrawer } from "./RecipeDrawer";
import { claudetteJson, cloneRecipe } from "./recipeModel";
import {
  click,
  fakeValidate,
  field,
  flush,
  makeRecipe,
  mustField,
  ROLES_LUA,
  roleOf,
  setSelect,
  setText,
  settle,
} from "./recipeTestKit";

const realHandleFactoryUpdated = useAppStore.getState().handleFactoryUpdated;

let root: Root;
let container: HTMLElement;
let onClose: Mock<() => void>;
let factory: Factory;

const text = () => document.body.textContent ?? "";
const save = () => mustField<HTMLButtonElement>("drawer.save", document.body);

/** Shows the store's factory, as the header does, so a refreshed row reaches the drawer. */
function Live() {
  const f = useAppStore((s) => s.factories.find((x) => x.id === "f1"));
  return f ? <RecipeDrawer factory={f} onClose={onClose} /> : null;
}

async function mount(over: Partial<Factory> = {}) {
  factory = makeFactory("f1", { recipe: makeRecipe(), repository_id: "repo-1", ...over });
  useAppStore.setState({ factories: [factory], statusByFactory: {} });
  await act(async () => {
    root.render(<Live />);
  });
  await settle();
}

/** Edit the fix role's name, which any recipe accepts. */
const edit = (value = "Address findings") =>
  setText(mustField<HTMLInputElement>("fix.label", document.body), value);

describe("RecipeDrawer", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe, scriptEdited: boolean) => fakeValidate(r, scriptEdited));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue(["lead", "worker"]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: makeRecipe(), source: "repo", issues: [], max_workers: null });
    mocks.updateFactorySettings.mockImplementation(async (id: string, patch: { recipe: Recipe }) =>
      makeFactory(id, { recipe: patch.recipe }),
    );
    onClose = vi.fn<() => void>();
    useAppStore.setState({
      repositories: [{ id: "repo-1", name: "Repo", path: "/tmp/repo-1" }] as never,
      agentBackends: [],
      recipeDrafts: {},
      handleFactoryUpdated: realHandleFactoryUpdated,
    });
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("opens on the factory's recipe, says changes apply to later runs, and cannot save an untouched recipe", async () => {
    await mount();
    expect(text()).toContain("Recipe of Build factories");
    expect(text()).toContain("Changes apply to runs planned after you save. Agents that are already running keep their settings.");
    expect(mustField<HTMLInputElement>("fix.label", document.body).value).toBe("Fix");
    expect(save().disabled).toBe(true);
    expect(field("drawer.discard", document.body)).toHaveProperty("disabled", true);
  });

  it("says where the recipe came from when it still matches, and when it does not", async () => {
    await mount();
    expect(mustField("drawer.origin", document.body).textContent).toBe("Same as this project's .claudette.json recipe.");
    act(() => root.unmount());
    root = createRoot(container);
    mocks.getRecipeForNewFactory.mockResolvedValue({ recipe: { roles: [], guidance: "" }, source: "default", issues: [], max_workers: null });
    await mount();
    expect(mustField("drawer.origin", document.body).textContent).toBe("Customized for this factory.");
  });

  describe("a Lua policy that sets roles", () => {
    const withPolicy = () => ({ ...makeRecipe(), workflow_lua: ROLES_LUA });
    const pickModel = () =>
      setSelect(mustField<HTMLSelectElement>("lead.agents.0.model", document.body), "anthropic::opus");
    const editPolicy = () =>
      setText(mustField<HTMLTextAreaElement>("workflow_lua", document.body), `${ROLES_LUA} -- mine`);

    it("does not block a model change, until the policy itself is edited", async () => {
      await mount({ recipe: withPolicy() });
      await pickModel();
      await settle();
      expect(save().disabled).toBe(false);
      await editPolicy();
      await settle();
      expect(save().disabled).toBe(true);
    });

    it("remembers with a kept draft whether its policy came from a template or was edited", async () => {
      mocks.listFactoryRecipeTemplates.mockResolvedValue([{ name: "Team", recipe: withPolicy() }]);
      const reopen = async () => {
        await act(async () => root.unmount());
        root = createRoot(container);
        await mount();
      };
      await mount();
      await click(mustField("templates.apply", document.body));
      await pickModel();
      await settle();
      expect(save().disabled).toBe(false);
      await reopen();
      expect(save().disabled).toBe(false);
      await editPolicy();
      await reopen();
      expect(save().disabled).toBe(true);
    });
  });

  describe("saving", () => {
    it("sends exactly the edited recipe once the backend has agreed, then refreshes the factory", async () => {
      const refreshed = vi.fn().mockResolvedValue(undefined);
      useAppStore.setState({ handleFactoryUpdated: refreshed } as never);
      await mount();
      await edit();
      expect(save().disabled).toBe(true); // checking the recipe
      expect(text()).toContain("Checking the recipe…");
      await settle();
      expect(save().disabled).toBe(false);

      await click(save());
      await flush();
      const expected = cloneRecipe(makeRecipe());
      roleOf(expected, "fix").label = "Address findings";
      expect(mocks.updateFactorySettings).toHaveBeenCalledTimes(1);
      expect(mocks.updateFactorySettings).toHaveBeenCalledWith("f1", { recipe: expected });
      expect(refreshed).toHaveBeenCalledWith({ factory_id: "f1" });
      expect(text()).toContain("Saved.");
      expect(save().disabled).toBe(true);
    });

    it("keeps a guidance-only edit and a model pick in what it sends", async () => {
      await mount();
      await setText(mustField<HTMLTextAreaElement>("guidance", document.body), "Changed.");
      await setSelect(mustField<HTMLSelectElement>("lead.agents.0.model", document.body), "anthropic::opus");
      await settle();
      await click(save());
      await flush();
      const sent = mocks.updateFactorySettings.mock.calls[0][1].recipe as Recipe;
      expect(sent.guidance).toBe("Changed.");
      expect(roleOf(sent, "lead").agents[0]).toEqual({ backend_id: "anthropic", model: "opus", effort: null });
    });

    it("does not save while the recipe has issues, and says so", async () => {
      await mount();
      await click(mustField("review.agents.add", document.body));
      await settle();
      expect(save().disabled).toBe(true);
      expect(text()).toContain("Fix the problems marked above to save.");
      await click(save());
      expect(mocks.updateFactorySettings).not.toHaveBeenCalled();

      await click(mustField("review.merge.add", document.body));
      await settle();
      expect(save().disabled).toBe(false);
    });

    it("does not save with an unknown skill, nor when the backend cannot be asked", async () => {
      mocks.checkFactoryRecipePrompts.mockResolvedValue([{ role: "fix", field: "prompt", issue: "unknown_skill", name: "ghost" }]);
      await mount();
      await edit();
      await settle();
      expect(save().disabled).toBe(true);

      mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
      mocks.validateFactoryRecipe.mockRejectedValue({ code: "db", message: "database is locked" });
      await edit("Other");
      await settle();
      expect(save().disabled).toBe(true);
      expect(text()).toContain("The recipe could not be checked: database is locked");
    });

    it("shows the backend's refusal with its code and keeps the edit", async () => {
      mocks.updateFactorySettings.mockRejectedValue({ code: "invalid", message: "factory f1 is archived" });
      await mount();
      await edit();
      await settle();
      await click(save());
      await flush();
      expect(text()).toContain("factory f1 is archived (invalid)");
      expect(mustField<HTMLInputElement>("fix.label", document.body).value).toBe("Address findings");
      expect(save().disabled).toBe(false);
    });

    it("a second click while saving sends nothing more", async () => {
      let release!: (f: Factory) => void;
      mocks.updateFactorySettings.mockReturnValue(new Promise<Factory>((r) => (release = r)));
      await mount();
      await edit();
      await settle();
      await click(save());
      expect(save().disabled).toBe(true);
      await click(save());
      expect(mocks.updateFactorySettings).toHaveBeenCalledTimes(1);
      await act(async () => release(makeFactory("f1", { recipe: cloneRecipe(factory.recipe) })));
    });
  });

  it("is read-only for an archived factory", async () => {
    await mount({ status: "archived" });
    expect(text()).toContain("This factory is archived, so its recipe can be read but not changed.");
    expect(document.body.querySelector("fieldset")!.disabled).toBe(true);
    expect(save().disabled).toBe(true);
    expect(field("templates.apply", document.body)).toBeNull();
    expect(mustField<HTMLButtonElement>("templates.reset", document.body).disabled).toBe(true);
  });

  it("cannot save once the factory is archived underneath an open draft", async () => {
    await mount();
    await edit();
    await settle();
    expect(save().disabled).toBe(false);
    await act(async () => {
      useAppStore.setState({
        statusByFactory: { f1: { status: "archived" } as never },
      });
    });
    expect(save().disabled).toBe(true);
    expect(text()).toContain("This factory is archived");
  });

  it("locks the editor while a save is in flight", async () => {
    let release!: (f: Factory) => void;
    mocks.updateFactorySettings.mockReturnValue(new Promise<Factory>((r) => (release = r)));
    await mount();
    await edit();
    await settle();
    await click(save());
    expect(document.body.querySelector("fieldset")!.disabled).toBe(true);
    await act(async () => release(makeFactory("f1", { recipe: cloneRecipe(factory.recipe) })));
    expect(document.body.querySelector("fieldset")!.disabled).toBe(false);
  });

  describe("the recipe changing elsewhere", () => {
    const rerender = async (next: Factory) => {
      await act(async () => {
        useAppStore.setState({ factories: [next] });
      });
      await settle();
    };

    it("says so, will not save over it, and Reload takes the new recipe", async () => {
      await mount();
      await edit();
      await settle();
      expect(save().disabled).toBe(false);
      await rerender(makeFactory("f1", { recipe: { ...makeRecipe(), guidance: "from the CLI" } }));
      expect(mustField("drawer.changed", document.body).textContent).toContain("changed somewhere else");
      expect(save().disabled).toBe(true);
      await click(save());
      expect(mocks.updateFactorySettings).not.toHaveBeenCalled();

      await click(mustField("drawer.reload", document.body));
      expect(field("drawer.changed", document.body)).toBeNull();
      expect(mustField<HTMLTextAreaElement>("guidance", document.body).value).toBe("from the CLI");
      expect(mustField<HTMLInputElement>("fix.label", document.body).value).toBe("Fix");
      expect(save().disabled).toBe(true); // nothing edited
    });

    it("does not call our own save a change elsewhere, before or after the row refreshes", async () => {
      useAppStore.setState({
        handleFactoryUpdated: async () => {
          useAppStore.setState({ factories: [makeFactory("f1", { recipe: sentRecipe() })] });
        },
      } as never);
      const sentRecipe = () => mocks.updateFactorySettings.mock.calls[0][1].recipe as Recipe;
      await mount();
      await edit();
      await settle();
      let finish!: () => void;
      const refresh = useAppStore.getState().handleFactoryUpdated;
      useAppStore.setState({
        handleFactoryUpdated: async (p: { factory_id: string }) => {
          await new Promise<void>((r) => (finish = r)); // the row has not been refreshed yet
          await refresh(p);
        },
      } as never);
      await click(save());
      await flush();
      expect(text()).toContain("Saved.");
      expect(field("drawer.changed", document.body)).toBeNull(); // factory still lags the save
      await act(async () => finish());
      await settle();
      expect(field("drawer.changed", document.body)).toBeNull();
    });
  });

  it("is not overwritten when the factory is updated elsewhere while it is open", async () => {
    await mount();
    await edit("Mine");
    const other = makeFactory("f1", { recipe: { ...makeRecipe(), guidance: "Changed by the CLI" } });
    await act(async () => {
      useAppStore.setState({ factories: [other] });
    });
    await settle();
    expect(mustField<HTMLInputElement>("fix.label", document.body).value).toBe("Mine");
    expect(mustField<HTMLTextAreaElement>("guidance", document.body).value).toBe(makeRecipe().guidance);
  });

  describe("closing", () => {
    it("closes at once when nothing changed", async () => {
      await mount();
      await click(mustField("drawer.close", document.body));
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("asks before dropping unsaved edits, from the button and from Escape", async () => {
      await mount();
      await edit();
      await click(mustField("drawer.close", document.body));
      expect(onClose).not.toHaveBeenCalled();
      expect(text()).toContain("Keep editing");
      await click([...document.body.querySelectorAll("button")].find((b) => b.textContent === "Keep editing")!);
      expect(text()).not.toContain("Discard and close");

      await act(async () => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      });
      expect(onClose).not.toHaveBeenCalled();
      await click(mustField("drawer.discard-close", document.body));
      expect(onClose).toHaveBeenCalledTimes(1);
    });

    it("counts a draft that is kept out of view as unsaved, until it is saved", async () => {
      const unsaved = () => hasUnsavedWork(useAppStore.getState());
      const leave = () => act(async () => root.render(null));
      await mount();
      await edit();
      await leave();
      expect(unsaved()).toBe(true);
      // One that can't be saved any more is not lost by quitting.
      useAppStore.setState({ factories: [{ ...factory, status: "archived" }] });
      expect(unsaved()).toBe(false);
      await mount();
      expect(unsaved()).toBe(true);
      await click(save());
      await settle();
      expect(unsaved()).toBe(false);
      await leave();
      expect(unsaved()).toBe(false);
    });

    it("discards edits back to the saved recipe", async () => {
      await mount();
      expect(hasUnsavedWork(useAppStore.getState())).toBe(false);
      await edit();
      expect(hasUnsavedWork(useAppStore.getState())).toBe(true);
      await click(mustField("drawer.discard", document.body));
      expect(hasUnsavedWork(useAppStore.getState())).toBe(false);
      expect(mustField<HTMLInputElement>("fix.label", document.body).value).toBe("Fix");
      expect(save().disabled).toBe(true);
    });
  });

  describe("templates", () => {
    const tpl = (name: string, guidance: string): RecipeTemplate => ({ name, recipe: { ...makeRecipe(), guidance } });

    it("saves the edited recipe under a name, and says when it replaced one", async () => {
      mocks.listFactoryRecipeTemplates.mockResolvedValue([tpl("Mine", "old")]);
      mocks.saveFactoryRecipeTemplate.mockImplementation(async (name: string, recipe: Recipe) => [{ name, recipe }]);
      await mount();
      await edit();
      await settle();
      expect(mustField<HTMLButtonElement>("templates.save", document.body).disabled).toBe(true); // no name yet
      await setText(mustField<HTMLInputElement>("templates.name", document.body), "  Fresh ");
      await click(mustField("templates.save", document.body));
      await flush();
      const expected = cloneRecipe(makeRecipe());
      roleOf(expected, "fix").label = "Address findings";
      expect(mocks.saveFactoryRecipeTemplate).toHaveBeenCalledWith("Fresh", expected);
      expect(text()).toContain("Saved the template Fresh.");

      await setText(mustField<HTMLInputElement>("templates.name", document.body), "fresh");
      await click(mustField("templates.save", document.body));
      await flush();
      expect(text()).toContain("Replaced the template fresh.");
    });

    it("will not save a template while the recipe has problems", async () => {
      await mount();
      await click(mustField("review.agents.add", document.body));
      await settle();
      await setText(mustField<HTMLInputElement>("templates.name", document.body), "Broken");
      expect(mustField<HTMLButtonElement>("templates.save", document.body).disabled).toBe(true);
      expect(text()).toContain("Fix the problems above to save a template.");
    });

    it("shows the backend's refusal to store a template", async () => {
      mocks.saveFactoryRecipeTemplate.mockRejectedValue({ code: "recipe_invalid", message: "recipe is invalid: no lead" });
      await mount();
      await edit();
      await settle();
      await setText(mustField<HTMLInputElement>("templates.name", document.body), "X");
      await click(mustField("templates.save", document.body));
      await flush();
      expect(text()).toContain("recipe is invalid: no lead (recipe_invalid)");
    });

    it("applies a template to the draft without saving the factory, and marks the first as the default", async () => {
      mocks.listFactoryRecipeTemplates.mockResolvedValue([tpl("Team", "from the team"), tpl("Solo", "from solo")]);
      await mount();
      const items = document.body.querySelectorAll("[data-template]");
      expect(items[0].textContent).toContain("default");
      expect(items[1].textContent).not.toContain("default");
      await click(items[1].querySelector<HTMLElement>('[data-field="templates.apply"]')!);
      expect(mustField<HTMLTextAreaElement>("guidance", document.body).value).toBe("from solo");
      expect(text()).toContain("Applied Solo. Save to keep it.");
      expect(mocks.updateFactorySettings).not.toHaveBeenCalled();
      await settle();
      expect(save().disabled).toBe(false);
    });

    it("deletes a template only after a second click", async () => {
      mocks.listFactoryRecipeTemplates.mockResolvedValue([tpl("Team", "a"), tpl("Solo", "b")]);
      mocks.deleteFactoryRecipeTemplate.mockResolvedValue([tpl("Team", "a")]);
      await mount();
      const solo = () => document.body.querySelector('[data-template="Solo"]')!;
      await click(solo().querySelector<HTMLElement>('[data-field="templates.delete"]')!);
      expect(mocks.deleteFactoryRecipeTemplate).not.toHaveBeenCalled();
      await click(solo().querySelector<HTMLElement>('[data-field="templates.delete-confirm"]')!);
      await flush();
      expect(mocks.deleteFactoryRecipeTemplate).toHaveBeenCalledWith("Solo");
      expect(document.body.querySelector('[data-template="Solo"]')).toBeNull();
      expect(text()).toContain("Deleted the template Solo.");
    });

    it("resets the draft to the built-in default", async () => {
      const builtin: Recipe = { ...makeRecipe(), guidance: "built-in" };
      mocks.getDefaultFactoryRecipe.mockResolvedValue(builtin);
      await mount();
      await click(mustField("templates.reset", document.body));
      await flush();
      expect(mustField<HTMLTextAreaElement>("guidance", document.body).value).toBe("built-in");
      expect(text()).toContain("Reset to the built-in default. Save to keep it.");
      expect(mocks.updateFactorySettings).not.toHaveBeenCalled();
    });

    it("copies the draft as the .claudette.json text a repository commits", async () => {
      mocks.writeText.mockResolvedValue(undefined);
      await mount();
      await setText(mustField<HTMLTextAreaElement>("guidance", document.body), "Share me");
      await click(mustField("templates.copy", document.body));
      await flush();
      const copied = mocks.writeText.mock.calls[0][0] as string;
      const draft: Recipe = { ...makeRecipe(), guidance: "Share me" };
      expect(copied).toBe(claudetteJson(draft));
      expect((JSON.parse(copied) as { factory: { recipe: Recipe } }).factory.recipe).toEqual(draft);
      expect(text()).toContain("Copied to the clipboard.");
    });

    it("reports a clipboard that refuses", async () => {
      mocks.writeText.mockRejectedValue(new Error("no clipboard"));
      await mount();
      await click(mustField("templates.copy", document.body));
      await flush();
      expect(text()).toContain("no clipboard");
    });
  });
});
