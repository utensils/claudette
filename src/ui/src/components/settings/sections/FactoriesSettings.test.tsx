// @vitest-environment happy-dom

import "../../../i18n";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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
}));
vi.mock("../../../services/tauri", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../services/tauri")>();
  return { ...actual, ...mocks };
});

import type { Recipe } from "../../../types/factory";
import type { RecipeTemplate } from "../../../types/factoryRecipe";
import {
  click,
  fakeValidate,
  field,
  flush,
  makeRecipe,
  mustField,
  ROLES_LUA,
  setSelect,
  setText,
  settle,
} from "../../factory/recipe/recipeTestKit";
import { getAppSections } from "../SettingsSidebar";
import { FactoriesSettings } from "./FactoriesSettings";

let root: Root;
let container: HTMLElement;
const text = () => container.textContent ?? "";
const tpl = (name: string, guidance = "g"): RecipeTemplate => ({ name, recipe: { ...makeRecipe(), guidance } });

async function mount() {
  await act(async () => {
    root.render(<FactoriesSettings />);
  });
  await flush();
}

describe("FactoriesSettings", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    for (const fn of Object.values(mocks)) fn.mockReset();
    mocks.validateFactoryRecipe.mockImplementation(async (r: Recipe, scriptEdited: boolean) => fakeValidate(r, scriptEdited));
    mocks.checkFactoryRecipePrompts.mockResolvedValue([]);
    mocks.listFactoryBuiltinBriefs.mockResolvedValue([]);
    mocks.listSlashCommands.mockResolvedValue([]);
    mocks.listFactoryRecipeTemplates.mockResolvedValue([tpl("Team"), tpl("Solo")]);
    mocks.getDefaultFactoryRecipe.mockResolvedValue(makeRecipe());
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });

  afterEach(() => {
    act(() => root.unmount());
    container.remove();
    vi.useRealTimers();
  });

  it("is a section of app Settings, after Git", () => {
    const ids = getAppSections().map((s) => s.id);
    expect(ids.indexOf("factories")).toBe(ids.indexOf("git") + 1);
  });

  it("lists the templates, marking the first as the default for new factories", async () => {
    await mount();
    const items = container.querySelectorAll("[data-template]");
    expect([...items].map((i) => i.getAttribute("data-template"))).toEqual(["Team", "Solo"]);
    expect(items[0].textContent).toContain("default");
    expect(items[1].textContent).not.toContain("default");
    expect(text()).toContain("The first template is the recipe a new factory starts from");
  });

  it("starts a new template from the built-in default and saves it under the typed name", async () => {
    const created = { name: "Fresh", recipe: makeRecipe() };
    mocks.saveFactoryRecipeTemplate.mockResolvedValue([tpl("Team"), tpl("Solo"), created]);
    await mount();
    await click(mustField("settings.new", container));
    await flush();
    await settle();
    const saveButton = () => mustField<HTMLButtonElement>("settings.save", container);
    expect(saveButton().disabled).toBe(true); // no name
    await setText(mustField<HTMLInputElement>("settings.name", container), "Fresh");
    expect(saveButton().disabled).toBe(false);
    await click(saveButton());
    await flush();
    expect(mocks.saveFactoryRecipeTemplate).toHaveBeenCalledWith("Fresh", makeRecipe());
    expect(container.querySelector('[data-template="Fresh"]')).not.toBeNull();
    expect(container.querySelector('[data-testid="template-editor"]')).toBeNull();
  });

  it("saves a template whose Lua policy sets roles after a model change, unless the policy was edited", async () => {
    const recipe = { ...makeRecipe(), workflow_lua: ROLES_LUA };
    mocks.listFactoryRecipeTemplates.mockResolvedValue([{ name: "Team", recipe }]);
    await mount();
    await click(mustField("settings.edit", container));
    await setSelect(mustField<HTMLSelectElement>("lead.agents.0.model", container), "anthropic::opus");
    await settle();
    const saveButton = () => mustField<HTMLButtonElement>("settings.save", container);
    expect(saveButton().disabled).toBe(false);
    await setText(mustField<HTMLTextAreaElement>("workflow_lua", container), `${ROLES_LUA} -- mine`);
    await settle();
    expect(saveButton().disabled).toBe(true);
  });

  it("edits a template, keeps Save off while the recipe has issues, and says renaming adds a copy", async () => {
    mocks.saveFactoryRecipeTemplate.mockResolvedValue([tpl("Team", "edited"), tpl("Solo")]);
    await mount();
    await click(container.querySelector<HTMLElement>('[data-template="Team"] [data-field="settings.edit"]')!);
    await settle();
    expect(mustField<HTMLInputElement>("settings.name", container).value).toBe("Team");
    expect(mustField<HTMLTextAreaElement>("guidance", container).value).toBe("g");

    await click(mustField("review.agents.add", container));
    await settle();
    expect(mustField<HTMLButtonElement>("settings.save", container).disabled).toBe(true);
    await click(mustField("review.agents.1.remove", container));
    await settle();
    expect(mustField<HTMLButtonElement>("settings.save", container).disabled).toBe(false);

    await setText(mustField<HTMLInputElement>("settings.name", container), "Team v2");
    expect(text()).toContain("Saving under a new name adds a template and keeps Team.");
    await setText(mustField<HTMLInputElement>("settings.name", container), "Team");
    await setText(mustField<HTMLTextAreaElement>("guidance", container), "edited");
    expect(mustField<HTMLButtonElement>("settings.save", container).disabled).toBe(true); // checking
    await settle();
    await click(mustField("settings.save", container));
    await flush();
    expect(mocks.saveFactoryRecipeTemplate).toHaveBeenCalledWith("Team", { ...makeRecipe(), guidance: "edited" });
  });

  it("saves a template that names a project skill: names are not checked without a project", async () => {
    mocks.checkFactoryRecipePrompts.mockResolvedValue([
      { role: "fix", field: "prompt", issue: "unknown_skill", name: "project-only" },
    ]);
    mocks.saveFactoryRecipeTemplate.mockResolvedValue([tpl("Team")]);
    await mount();
    await click(container.querySelector<HTMLElement>('[data-template="Team"] [data-field="settings.edit"]')!);
    await settle();
    expect(mustField("settings.no_prompt_check", container).textContent).toContain("not checked in a template");
    await setSelect(mustField<HTMLSelectElement>("fix.prompt.mode", container), "skill");
    await setText(mustField<HTMLInputElement>("fix.prompt.skill", container), "project-only");
    await settle();
    expect(mocks.checkFactoryRecipePrompts).not.toHaveBeenCalled();
    const saveButton = mustField<HTMLButtonElement>("settings.save", container);
    expect(saveButton.disabled).toBe(false);
    await click(saveButton);
    await flush();
    expect(mocks.saveFactoryRecipeTemplate).toHaveBeenCalledTimes(1);
  });

  it("cancels an edit without saving", async () => {
    await mount();
    await click(container.querySelector<HTMLElement>('[data-template="Solo"] [data-field="settings.edit"]')!);
    await click(mustField("settings.cancel", container));
    expect(mocks.saveFactoryRecipeTemplate).not.toHaveBeenCalled();
    expect(field("settings.name", container)).toBeNull();
  });

  it("deletes a template after a second click, and shows a refusal", async () => {
    mocks.deleteFactoryRecipeTemplate.mockResolvedValueOnce([tpl("Team")]);
    await mount();
    const solo = () => container.querySelector('[data-template="Solo"]')!;
    await click(solo().querySelector<HTMLElement>('[data-field="settings.delete"]')!);
    expect(mocks.deleteFactoryRecipeTemplate).not.toHaveBeenCalled();
    await click(solo().querySelector<HTMLElement>('[data-field="settings.delete-confirm"]')!);
    await flush();
    expect(mocks.deleteFactoryRecipeTemplate).toHaveBeenCalledWith("Solo");
    expect(container.querySelector('[data-template="Solo"]')).toBeNull();

    mocks.deleteFactoryRecipeTemplate.mockRejectedValueOnce({ code: "not_found", message: "no such template" });
    const team = () => container.querySelector('[data-template="Team"]')!;
    await click(team().querySelector<HTMLElement>('[data-field="settings.delete"]')!);
    await click(team().querySelector<HTMLElement>('[data-field="settings.delete-confirm"]')!);
    await flush();
    expect(text()).toContain("no such template");
  });

  it("says so when there are no templates", async () => {
    mocks.listFactoryRecipeTemplates.mockResolvedValue([]);
    await mount();
    expect(text()).toContain("No templates yet.");
  });
});
