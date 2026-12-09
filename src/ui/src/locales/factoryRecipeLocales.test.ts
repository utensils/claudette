import { describe, expect, it } from "vitest";
import de from "./de/factoryRecipe.json";
import en from "./en/factoryRecipe.json";
import es from "./es/factoryRecipe.json";
import fr from "./fr/factoryRecipe.json";
import ja from "./ja/factoryRecipe.json";
import ptBR from "./pt-BR/factoryRecipe.json";
import zhCN from "./zh-CN/factoryRecipe.json";

type Tree = { [key: string]: string | Tree };

function flatten(tree: Tree, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(tree)) {
    if (typeof value === "string") out[prefix + key] = value;
    else Object.assign(out, flatten(value, `${prefix}${key}.`));
  }
  return out;
}

const placeholders = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();
const base = flatten(en);

describe("factoryRecipe.json locales", () => {
  const others: [string, Tree][] = [
    ["de", de],
    ["es", es],
    ["fr", fr],
    ["ja", ja],
    ["pt-BR", ptBR],
    ["zh-CN", zhCN],
  ];

  it.each(others)("%s has exactly the English keys and placeholders, none left in English", (_lang, tree) => {
    const flat = flatten(tree);
    expect(Object.keys(flat).sort()).toEqual(Object.keys(base).sort());
    for (const [key, value] of Object.entries(base)) {
      expect(placeholders(flat[key]), key).toEqual(placeholders(value));
      expect(flat[key].trim(), key).not.toBe("");
    }
  });

  it("has no count-based strings that would need plural forms", () => {
    expect(Object.keys(base).filter((k) => /_(one|other)$/.test(k) || base[k].includes("{{count}}"))).toEqual([]);
  });
});
