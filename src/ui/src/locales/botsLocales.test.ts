import { describe, expect, it } from "vitest";
import deChat from "./de/chat.json";
import de from "./de/settings.json";
import enChat from "./en/chat.json";
import en from "./en/settings.json";
import esChat from "./es/chat.json";
import es from "./es/settings.json";
import frChat from "./fr/chat.json";
import fr from "./fr/settings.json";
import jaChat from "./ja/chat.json";
import ja from "./ja/settings.json";
import ptBRChat from "./pt-BR/chat.json";
import ptBR from "./pt-BR/settings.json";
import zhCNChat from "./zh-CN/chat.json";
import zhCN from "./zh-CN/settings.json";

type Dict = Record<string, string>;
const placeholders = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();

const FILES: [string, Dict, (key: string) => boolean, [string, Dict][]][] = [
  [
    "settings.json",
    en,
    (k) => /^(bots|bundle|workflows)_/.test(k) || k === "nav_bots" || k === "plugins_kind_decision",
    [["de", de], ["es", es], ["fr", fr], ["ja", ja], ["pt-BR", ptBR], ["zh-CN", zhCN]],
  ],
  [
    "chat.json",
    enChat,
    (k) => k.startsWith("bot_"),
    [["de", deChat], ["es", esChat], ["fr", frChat], ["ja", jaChat], ["pt-BR", ptBRChat], ["zh-CN", zhCNChat]],
  ],
];

/** The text a plural key counts, if English has both of its forms for it. */
function counted(key: string, english: Dict): string | undefined {
  const stem = /^(.*)_(one|few|many|other)$/.exec(key)?.[1];
  return stem && `${stem}_one` in english && `${stem}_other` in english ? stem : undefined;
}

/** English's keys as `lang` needs them: one for each of its plural forms. */
function keysFor(lang: string, keys: string[], english: Dict): string[] {
  const forms = new Intl.PluralRules(lang).resolvedOptions().pluralCategories;
  return keys.flatMap((key) => {
    const stem = counted(key, english);
    return stem ? forms.map((form) => `${stem}_${form}`) : [key];
  });
}

describe.each(FILES)("bot, workflow and bundle strings in %s", (_file, base, isBotKey, others) => {
  const botKeys = (dict: Dict) => Object.keys(dict).filter(isBotKey).sort();

  it("are found", () => {
    expect(botKeys(base).length).toBeGreaterThan(0);
  });

  it.each(others)("%s has the English keys, its plural forms and the placeholders", (lang, dict) => {
    const needed = keysFor(lang, botKeys(base), base);
    expect(botKeys(dict)).toEqual(expect.arrayContaining(needed));
    // Besides those, only an English form the language never picks.
    expect(botKeys(dict).filter((key) => !needed.includes(key) && !(key in base))).toEqual([]);
    for (const key of botKeys(dict)) {
      const stem = counted(key, base);
      const english = base[key] ?? base[`${stem}_other`];
      expect(dict[key].trim(), key).not.toBe("");
      expect(placeholders(dict[key]), key).toEqual(placeholders(english));
    }
  });
});
