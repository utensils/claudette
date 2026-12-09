import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { METRIC_DETAIL_CONFIGS, splitLabelKey } from "./metricConfigs";

const LOCALES_DIR = join(__dirname, "..", "..", "..", "locales");
const LOCALES = ["en", "de", "es", "fr", "ja", "pt-BR", "zh-CN"];

function dashboard(lang: string): Record<string, string> {
  return JSON.parse(readFileSync(join(LOCALES_DIR, lang, "dashboard.json"), "utf8"));
}

/** The keys the detail modal and its tiles added. */
const en = dashboard("en");
const NEW_KEYS = Object.keys(en).filter(
  (k) => k === "range_all" || k.startsWith("detail_") || k.startsWith("metric_"),
);

describe("metric detail strings", () => {
  it("covers every locale directory", () => {
    // Directories only: test files also live beside the locale folders.
    const dirs = readdirSync(LOCALES_DIR, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name);
    expect(dirs.sort()).toEqual([...LOCALES].sort());
  });

  it("has every key the configs use in English", () => {
    const used = Object.values(METRIC_DETAIL_CONFIGS).flatMap((c) => [
      c.titleKey,
      ...c.split.map((s) => splitLabelKey(c, s)),
      ...c.columns.map((col) => `detail_col_${col.key}`),
    ]);
    for (const key of used) expect(NEW_KEYS).toContain(key);
  });

  it.each(LOCALES)("%s has every new key, non-empty, with the same placeholders", (lang) => {
    const strings = dashboard(lang);
    for (const key of NEW_KEYS) {
      expect(typeof strings[key], `${lang}:${key}`).toBe("string");
      expect(strings[key].trim(), `${lang}:${key}`).not.toBe("");
      const vars = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();
      expect(vars(strings[key]), `${lang}:${key}`).toEqual(vars(en[key]));
    }
  });
});
