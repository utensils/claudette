import { describe, expect, it } from "vitest";
import de from "./de/settings.json";
import en from "./en/settings.json";
import es from "./es/settings.json";
import fr from "./fr/settings.json";
import ja from "./ja/settings.json";
import ptBR from "./pt-BR/settings.json";
import zhCN from "./zh-CN/settings.json";

const botKeys = (dict: Record<string, string>) =>
  Object.keys(dict)
    .filter((k) => k.startsWith("bots_") || k === "nav_bots")
    .sort();
const placeholders = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();

describe("bot strings in settings.json", () => {
  const others: [string, Record<string, string>][] = [
    ["de", de],
    ["es", es],
    ["fr", fr],
    ["ja", ja],
    ["pt-BR", ptBR],
    ["zh-CN", zhCN],
  ];

  it.each(others)("%s has exactly the English keys and placeholders", (_lang, dict) => {
    const base: Record<string, string> = en;
    expect(botKeys(dict)).toEqual(botKeys(base));
    for (const key of botKeys(base)) {
      expect(dict[key].trim(), key).not.toBe("");
      expect(placeholders(dict[key]), key).toEqual(placeholders(base[key]));
    }
  });
});
