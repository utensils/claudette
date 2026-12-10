// Translation rule for the factory oversight wave: English and French are
// written properly; the other five locales must carry the same keys,
// translated on a best-effort basis, never left empty. Later workers only add
// keys to these namespaces (plurals use the `_one` / `_other` pairing).
import { describe, expect, it } from "vitest";
import i18n from "../i18n";

const NAMESPACES = [
  "factoryOverview",
  "factoryDetail",
  "factoryPortfolio",
  "factoryStart",
  "factoryLoop",
] as const;
const LANGUAGES = ["en", "de", "es", "fr", "ja", "pt-BR", "zh-CN"] as const;

type Tree = { [key: string]: string | Tree };

const files = import.meta.glob<Tree>("./*/factory{Overview,Detail,Portfolio,Start,Loop}.json", {
  eager: true,
  import: "default",
});

function load(lang: string, ns: string): Tree {
  const tree = files[`./${lang}/${ns}.json`];
  if (!tree) throw new Error(`missing locales/${lang}/${ns}.json`);
  return tree;
}

function flatten(tree: Tree, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(tree)) {
    if (typeof value === "string") out[prefix + key] = value;
    else Object.assign(out, flatten(value, `${prefix}${key}.`));
  }
  return out;
}

const placeholders = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();

describe.each(NAMESPACES)("%s locales", (ns) => {
  const base = flatten(load("en", ns));

  it("has a title in English", () => {
    expect(base.title?.trim()).toBeTruthy();
  });

  it.each(LANGUAGES.filter((l) => l !== "en"))(
    "%s has exactly the English keys and placeholders, none empty",
    (lang) => {
      const flat = flatten(load(lang, ns));
      expect(Object.keys(flat).sort()).toEqual(Object.keys(base).sort());
      for (const [key, value] of Object.entries(base)) {
        expect(placeholders(flat[key]), key).toEqual(placeholders(value));
        expect(flat[key].trim(), key).not.toBe("");
      }
    },
  );

  it("has both plural forms of every count string in every locale", () => {
    for (const lang of LANGUAGES) {
      const flat = flatten(load(lang, ns));
      for (const key of Object.keys(flat)) {
        if (key.endsWith("_one")) expect(flat, `${lang} ${key}`).toHaveProperty(key.replace(/_one$/, "_other"));
        if (key.endsWith("_other")) expect(flat, `${lang} ${key}`).toHaveProperty(key.replace(/_other$/, "_one"));
      }
    }
  });

  it("is registered and renders its title in English and French", () => {
    expect(i18n.getFixedT("en", ns)("title")).toBe(load("en", ns).title);
    expect(i18n.getFixedT("fr", ns)("title")).toBe(load("fr", ns).title);
  });
});
