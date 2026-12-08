// @vitest-environment happy-dom

import i18n from "../../../i18n";
import { act, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { Recipe } from "../../../types/factory";
import { PermissionAsksSection } from "./PermissionAsksSection";
import { claudetteJson, sameRecipe } from "./recipeModel";
import { recipeIssueText } from "./recipeIssueText";
import { click, makeRecipe, mustField, setText, field } from "./recipeTestKit";

const seen: { recipe: Recipe } = { recipe: makeRecipe() };

function Harness({ initial, over = 0 }: { initial: Recipe; over?: number }) {
  const [recipe, setRecipe] = useState(initial);
  seen.recipe = recipe;
  return <PermissionAsksSection recipe={recipe} onChange={setRecipe} overCeilingCount={over} />;
}

let root: Root;
let container: HTMLElement;
const mount = async (initial: Recipe, over = 0) => {
  await act(async () => {
    root.render(<Harness initial={initial} over={over} />);
  });
};
const radio = (name: string) =>
  [...container.querySelectorAll<HTMLElement>('[role="radio"]')].find((r) => r.textContent === name)!;

describe("PermissionAsksSection", () => {
  beforeEach(() => {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  });
  afterEach(() => {
    act(() => root.unmount());
    container.remove();
  });

  it("a recipe without the field reads as Owner, shows no command list and says what the lead may never allow", async () => {
    await mount(makeRecipe());
    expect(radio("Owner").getAttribute("aria-checked")).toBe("true");
    expect(radio("Lead decides").getAttribute("aria-checked")).toBe("false");
    expect(field("lead-allowable-commands", container)).toBeNull();
    expect(container.textContent).toContain("never allow shells, deletes, network tools");
    expect("permission_asks" in seen.recipe).toBe(false);
  });

  it("an unknown stored value reads as Owner", async () => {
    await mount({ ...makeRecipe(), permission_asks: "everyone" as never });
    expect(radio("Owner").getAttribute("aria-checked")).toBe("true");
  });

  it("Lead decides writes the field and reveals the command list; Owner again gives back the original recipe", async () => {
    const original = makeRecipe();
    await mount(original);
    await click(radio("Lead decides"));
    expect(seen.recipe.permission_asks).toBe("lead");
    expect(field("lead-allowable-commands", container)).not.toBeNull();
    await click(radio("Owner"));
    expect("permission_asks" in seen.recipe).toBe(false);
    expect(field("lead-allowable-commands", container)).toBeNull();
    expect(sameRecipe(seen.recipe, original)).toBe(true);
  });

  it("the command list is one command per line, keeps a line being typed, and clears the key when empty", async () => {
    await mount({ ...makeRecipe(), permission_asks: "lead" });
    const box = () => mustField<HTMLTextAreaElement>("lead-allowable-commands", container);
    await setText(box(), "cargo test\n");
    expect(seen.recipe.lead_allowable_commands).toEqual(["cargo test"]);
    expect(box().value).toBe("cargo test\n");
    await setText(box(), "cargo test\n  cargo   clippy  \n\n");
    expect(seen.recipe.lead_allowable_commands).toEqual(["cargo test", "cargo   clippy"]);
    await setText(box(), "");
    expect("lead_allowable_commands" in seen.recipe).toBe(false);
  });

  it("under Owner, hidden commands with over-ceiling problems get a hint that they are kept; no hint otherwise or under Lead", async () => {
    const kept = { ...makeRecipe(), lead_allowable_commands: ["rm -rf x"] };
    await mount(kept, 1);
    expect(field("lead-commands-kept", container)?.textContent).toContain("kept");
    await click(radio("Lead decides"));
    expect(field("lead-commands-kept", container)).toBeNull();
    await act(async () => root.unmount());
    root = createRoot(container);
    await mount(kept, 0);
    expect(field("lead-commands-kept", container)).toBeNull();
  });

  it("states that an allowed command runs project code and that Codex retries outside its sandbox", async () => {
    await mount({ ...makeRecipe(), permission_asks: "lead" });
    expect(container.textContent).toContain("runs the project’s own code");
    expect(container.textContent).toContain("without the sandbox and without asking");
  });

  it("shows the saved commands", async () => {
    await mount({ ...makeRecipe(), permission_asks: "lead", lead_allowable_commands: ["make test", "make lint"] });
    expect(mustField<HTMLTextAreaElement>("lead-allowable-commands", container).value).toBe("make test\nmake lint");
  });
});

describe("the recipe as .claudette.json", () => {
  it("carries both fields when set and neither when not (a recipe saved before this setting is unchanged)", () => {
    const plain = JSON.parse(claudetteJson(makeRecipe())).factory.recipe;
    expect("permission_asks" in plain).toBe(false);
    expect("lead_allowable_commands" in plain).toBe(false);
    const set = JSON.parse(
      claudetteJson({ ...makeRecipe(), permission_asks: "lead", lead_allowable_commands: ["cargo test"] }),
    ).factory.recipe;
    expect(set.permission_asks).toBe("lead");
    expect(set.lead_allowable_commands).toEqual(["cargo test"]);
  });
});

describe("recipeIssueText", () => {
  it("names a lead-allowable command over the ceiling, counting from 1", () => {
    const t = i18n.getFixedT("en", "factory");
    expect(
      recipeIssueText({ issue: "lead_command_over_ceiling", index: 1, command: "rm -rf x", why: "it deletes files" }, t),
    ).toBe("Command 2 the lead may allow (rm -rf x) is over the limit: it deletes files");
  });
});
