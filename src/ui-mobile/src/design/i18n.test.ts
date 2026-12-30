import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, it } from "vitest";
import i18n, { SUPPORTED_LANGUAGES, detectLanguage, loadResources } from "../i18n";

const src = resolve(__dirname, "..");
const resources = loadResources();

function flatten(obj: Record<string, unknown>, prefix = ""): string[] {
  return Object.entries(obj).flatMap(([k, v]) =>
    typeof v === "object" && v !== null
      ? flatten(v as Record<string, unknown>, `${prefix}${k}.`)
      : [`${prefix}${k}`],
  );
}

describe("locales", () => {
  it("ships the same language folders as the desktop", () => {
    expect(Object.keys(resources).sort()).toEqual([...SUPPORTED_LANGUAGES].sort());
  });

  it("gives every language the same namespace files as English", () => {
    const en = Object.keys(resources.en).sort();
    for (const lang of SUPPORTED_LANGUAGES) expect(Object.keys(resources[lang]).sort()).toEqual(en);
  });

  it("has no key in another language that English lacks", () => {
    for (const lang of SUPPORTED_LANGUAGES) {
      for (const [ns, bundle] of Object.entries(resources[lang])) {
        const english = new Set(flatten(resources.en[ns] as Record<string, unknown>));
        const extra = flatten(bundle as Record<string, unknown>).filter((k) => !english.has(k));
        expect(extra, `${lang}/${ns}`).toEqual([]);
      }
    }
  });

  it("falls back to English for a key a language has not translated", async () => {
    await i18n.changeLanguage("de");
    expect(i18n.t("back")).toBe("Back");
    await i18n.changeLanguage("en");
  });

  it("detects the device language, else English", () => {
    expect(detectLanguage("fr-CA")).toBe("fr");
    expect(detectLanguage("pt-br")).toBe("pt-BR");
    expect(detectLanguage("zh-CN")).toBe("zh-CN");
    expect(detectLanguage("sv")).toBe("en");
    expect(detectLanguage(undefined)).toBe("en");
  });
});

describe("keys used in source exist in English", () => {
  // Static scan: `useTranslation("ns")` then `t("key")` in the same file, and
  // `t("ns:key")`. A key built at runtime is covered by the gallery render test.
  function sourceFiles(d: string): string[] {
    return readdirSync(d, { withFileTypes: true }).flatMap((e) => {
      const p = join(d, e.name);
      if (e.isDirectory()) return e.name === "node_modules" || e.name === "locales" ? [] : sourceFiles(p);
      return /\.tsx?$/.test(e.name) && !/\.test\.tsx?$/.test(e.name) ? [p] : [];
    });
  }

  // Legacy screens predate i18n and are not scanned for keys.
  const files = sourceFiles(join(src, "design"));
  const has = (ns: string, key: string) => {
    const bundle = resources.en[ns] as Record<string, unknown> | undefined;
    if (!bundle) return false;
    return key in bundle || key.split(".").reduce<unknown>((o, k) => (o as Record<string, unknown> | undefined)?.[k], bundle) !== undefined
      || `${key}_other` in bundle;
  };

  it("finds every literal key", () => {
    const missing: string[] = [];
    let seen = 0;
    for (const file of files) {
      const text = readFileSync(file, "utf8");
      const ns = /useTranslation\("([a-z-]+)"\)/.exec(text)?.[1];
      for (const m of text.matchAll(/\bt\(\s*"([A-Za-z0-9_.:-]+)"/g)) {
        const [prefix, key] = m[1].includes(":") ? m[1].split(":") : [ns, m[1]];
        if (!prefix) continue;
        seen++;
        if (!has(prefix, key)) missing.push(`${file.replace(src, "")}: ${prefix}:${key}`);
      }
      // Keys named in lookup tables (`as const satisfies Record<..., string>`).
      for (const m of text.matchAll(/:\s*"((?:agent_status|model_source)_[a-z_]+)"/g)) {
        seen++;
        if (!has("common", m[1])) missing.push(`${file.replace(src, "")}: common:${m[1]}`);
      }
    }
    expect(seen).toBeGreaterThan(20);
    expect(missing).toEqual([]);
  });
});
