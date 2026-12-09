import { describe, expect, it } from "vitest";
import de from "./de/factory.json";
import en from "./en/factory.json";
import es from "./es/factory.json";
import fr from "./fr/factory.json";
import ja from "./ja/factory.json";
import ptBR from "./pt-BR/factory.json";
import zhCN from "./zh-CN/factory.json";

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

describe("factory.json locales", () => {
  const others: [string, Tree][] = [
    ["de", de],
    ["es", es],
    ["fr", fr],
    ["ja", ja],
    ["pt-BR", ptBR],
    ["zh-CN", zhCN],
  ];

  it.each(others)("%s has exactly the English keys and placeholders", (_lang, tree) => {
    const flat = flatten(tree);
    expect(Object.keys(flat).sort()).toEqual(Object.keys(base).sort());
    for (const [key, value] of Object.entries(base)) {
      expect(placeholders(flat[key]), key).toEqual(placeholders(value));
    }
  });

  it("every count string has both plural forms in every locale", () => {
    for (const tree of [en, ...others.map(([, t]) => t)] as Tree[]) {
      const flat = flatten(tree);
      for (const key of Object.keys(flat)) {
        if (key.endsWith("_one")) expect(flat, key).toHaveProperty(key.replace(/_one$/, "_other"));
        if (key.endsWith("_other")) expect(flat, key).toHaveProperty(key.replace(/_other$/, "_one"));
      }
    }
  });
});
