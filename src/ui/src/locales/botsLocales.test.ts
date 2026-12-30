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

describe.each(FILES)("bot, workflow and bundle strings in %s", (_file, base, isBotKey, others) => {
  const botKeys = (dict: Dict) => Object.keys(dict).filter(isBotKey).sort();

  it("are found", () => {
    expect(botKeys(base).length).toBeGreaterThan(0);
  });

  it.each(others)("%s has exactly the English keys and placeholders", (_lang, dict) => {
    expect(botKeys(dict)).toEqual(botKeys(base));
    for (const key of botKeys(base)) {
      expect(dict[key].trim(), key).not.toBe("");
      expect(placeholders(dict[key]), key).toEqual(placeholders(base[key]));
    }
  });
});
