import { describe, expect, it } from "vitest";
import i18n, { SUPPORTED_LANGUAGES } from "../i18n";

type Tree = { [key: string]: string | Tree };

const appChatFiles = import.meta.glob<Tree>("./*/appChat.json", {
  eager: true,
  import: "default",
});

const sidebarFiles = import.meta.glob<Record<string, string>>("./*/sidebar.json", {
  eager: true,
  import: "default",
});

const settingsFiles = import.meta.glob<Record<string, string>>("./*/settings.json", {
  eager: true,
  import: "default",
});

const commonFiles = import.meta.glob<Record<string, string>>("./*/common.json", {
  eager: true,
  import: "default",
});

function flatten(tree: Tree, prefix = ""): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [key, value] of Object.entries(tree)) {
    if (typeof value === "string") out[prefix + key] = value;
    else Object.assign(out, flatten(value, `${prefix}${key}.`));
  }
  return out;
}

const placeholders = (s: string) => (s.match(/{{\w+}}/g) ?? []).sort();

describe("appChat.json locales", () => {
  const base = flatten(appChatFiles["./en/appChat.json"]);

  it.each(SUPPORTED_LANGUAGES.filter((l) => l !== "en"))(
    "%s has exact English keys, matching placeholders, and non-empty values",
    (lang) => {
      const tree = appChatFiles[`./${lang}/appChat.json`];
      expect(tree).toBeDefined();
      const flat = flatten(tree);
      expect(Object.keys(flat).sort()).toEqual(Object.keys(base).sort());
      for (const [key, value] of Object.entries(base)) {
        expect(placeholders(flat[key]), key).toEqual(placeholders(value));
        expect(flat[key].trim(), key).not.toBe("");
      }
    },
  );

  it("every count string has both _one and _other forms in every locale", () => {
    for (const lang of SUPPORTED_LANGUAGES) {
      const flat = flatten(appChatFiles[`./${lang}/appChat.json`]);
      for (const key of Object.keys(flat)) {
        if (key.endsWith("_one")) {
          expect(flat, `${lang} ${key}`).toHaveProperty(key.replace(/_one$/, "_other"));
        }
        if (key.endsWith("_other")) {
          expect(flat, `${lang} ${key}`).toHaveProperty(key.replace(/_other$/, "_one"));
        }
      }
    }
  });

  it("is registered in i18n and includes Claudette Chat keys across sidebar, settings, and common", () => {
    for (const lang of SUPPORTED_LANGUAGES) {
      expect(i18n.getFixedT(lang, "appChat")("title")).toBeTruthy();
      expect(sidebarFiles[`./${lang}/sidebar.json`].nav_claudette_chat).toBeTruthy();
      expect(sidebarFiles[`./${lang}/sidebar.json`].nav_claudette_chat_needs_you).toBeTruthy();
      expect(
        settingsFiles[`./${lang}/settings.json`].keyboard_action_toggle_claudette_chat,
      ).toBeTruthy();
      expect(
        commonFiles[`./${lang}/common.json`].palette_cmd_open_claudette_chat,
      ).toBeTruthy();
      expect(
        commonFiles[`./${lang}/common.json`].palette_cmd_toggle_claudette_chat_drawer,
      ).toBeTruthy();
    }
  });
});
