import { describe, expect, it } from "vitest";
import enDocuments from "./locales/en/documents.json";
import frDocuments from "./locales/fr/documents.json";
import enSettings from "./locales/en/settings.json";
import frSettings from "./locales/fr/settings.json";

// Documents ships `en` and `fr` complete; the other locales fall back to
// English (decision D16 of the Documents effort). These checks cover the whole `documents` namespace and
// the Documents keys in `settings`, so a new string cannot ship untranslated.

type Tree = { [key: string]: string | Tree };

function flatten(tree: Tree, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(tree)) {
    if (typeof value === "string") out[prefix + key] = value;
    else Object.assign(out, flatten(value, `${prefix}${key}.`));
  }
  return out;
}

function documentsKeys(tree: Record<string, string>): Record<string, string> {
  return Object.fromEntries(
    Object.entries(tree).filter(([k]) => k === "nav_documents" || k.startsWith("documents_")),
  );
}

const namespaces: Array<{ name: string; en: Record<string, string>; fr: Record<string, string> }> = [
  { name: "documents", en: flatten(enDocuments as Tree), fr: flatten(frDocuments as Tree) },
  {
    name: "settings",
    en: documentsKeys(flatten(enSettings as Tree)),
    fr: documentsKeys(flatten(frSettings as Tree)),
  },
];

const PLURAL = /_(zero|one|two|few|many|other)$/;
const frForms = new Intl.PluralRules("fr").resolvedOptions().pluralCategories;
const enForms = new Intl.PluralRules("en").resolvedOptions().pluralCategories;

const placeholders = (value: string) => [...value.matchAll(/\{\{\s*(\w+)\s*\}\}/g)].map((m) => m[1]).sort();

/** Values that are legitimately the same word in English and French. Keep it
 *  short and exact; a value with no word of two letters left after the
 *  placeholders are removed (`v{{n}}`, `{{size}} · {{words}}`) needs no entry. */
const IDENTICAL_IN_FRENCH = new Set([
  "Document",
  "document",
  "Documents",
  "Versions",
  "CLI",
  "HTML",
  // The same word in French.
  "Date",
  "{{count}} document",
  "{{count}} documents",
  "{{count}} version",
  "{{count}} versions",
  // "version" is the same word in French.
  "{{title}}, version {{version}}",
  // "doc" is the usual French abbreviation of "document" too.
  "doc · v{{version}}",
]);

function needsTranslation(value: string): boolean {
  if (IDENTICAL_IN_FRENCH.has(value)) return false;
  return /\p{L}{2,}/u.test(value.replace(/\{\{[^}]*\}\}/g, ""));
}

describe.each(namespaces)("$name: Documents strings in en and fr", ({ en, fr }) => {
  // en only has _one and _other. A key like `ask.too_many` is not a plural
  // form: a base counts as plural only when en has its _one or _other form.
  const pluralBases = new Set(
    Object.keys(en)
      .filter((k) => /_(one|other)$/.test(k))
      .map((k) => k.replace(PLURAL, "")),
  );
  const baseOf = (key: string) => {
    const base = key.replace(PLURAL, "");
    return pluralBases.has(base) ? base : key;
  };
  const enBases = new Set(Object.keys(en).map(baseOf));

  it("has every en key in fr, with every plural form fr needs", () => {
    const missing: string[] = [];
    for (const base of enBases) {
      if (pluralBases.has(base)) {
        for (const form of frForms) if (!(`${base}_${form}` in fr)) missing.push(`${base}_${form}`);
        for (const form of enForms) if (!(`${base}_${form}` in en)) missing.push(`en:${base}_${form}`);
      } else if (!(base in fr)) {
        missing.push(base);
      }
    }
    expect(missing).toEqual([]);
  });

  it("has no fr key that en lacks", () => {
    const extra = Object.keys(fr).filter((k) => {
      const base = baseOf(k);
      return base !== k ? !PLURAL.test(k) : !(k in en);
    });
    expect(extra).toEqual([]);
  });

  it("uses the same placeholders in every value", () => {
    const mismatched: string[] = [];
    for (const [key, value] of Object.entries(fr)) {
      const base = baseOf(key);
      const source = base !== key ? en[`${base}_other`] : en[key];
      if (source === undefined) continue;
      if (placeholders(value).join() !== placeholders(source).join()) mismatched.push(key);
    }
    expect(mismatched).toEqual([]);
  });

  it("leaves no English in fr", () => {
    const untranslated = Object.entries(fr)
      .filter(([key, value]) => {
        const base = baseOf(key);
        const source = base !== key ? en[`${base}_${key.slice(base.length + 1)}`] : en[key];
        return source !== undefined && value === source && needsTranslation(value);
      })
      .map(([key]) => key);
    expect(untranslated).toEqual([]);
  });
});
