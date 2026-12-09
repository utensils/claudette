import i18n from "i18next";
import { initReactI18next } from "react-i18next";

// Same libraries and layout as the desktop (src/ui/src/i18n.ts): one folder per
// language under locales/, one JSON file per namespace, English is the source
// and the fallback. Unlike the desktop, the files are found with a glob, so a
// screen adds a namespace by adding `locales/en/<ns>.json` (and its type in
// types/i18next.d.ts) without editing this bootstrap.
export const SUPPORTED_LANGUAGES = ["en", "es", "pt-BR", "ja", "zh-CN", "de", "fr"] as const;
export type SupportedLanguage = (typeof SUPPORTED_LANGUAGES)[number];

export function isSupportedLanguage(lang: string): lang is SupportedLanguage {
  return (SUPPORTED_LANGUAGES as readonly string[]).includes(lang);
}

type Bundle = Record<string, unknown>;

const files = import.meta.glob<Bundle>("./locales/*/*.json", { eager: true, import: "default" });

/** `{ en: { common: {...}, gallery: {...} }, es: {...} }` from the locale files. */
export function loadResources(): Record<string, Record<string, Bundle>> {
  const resources: Record<string, Record<string, Bundle>> = {};
  for (const [path, bundle] of Object.entries(files)) {
    const match = /^\.\/locales\/([^/]+)\/([^/]+)\.json$/.exec(path);
    if (!match) continue;
    const [, lang, ns] = match;
    (resources[lang] ??= {})[ns] = bundle;
  }
  return resources;
}

/** The device language when we ship it (`fr-CA` becomes `fr`), else English. */
export function detectLanguage(tag: string | undefined): SupportedLanguage {
  if (!tag) return "en";
  if (isSupportedLanguage(tag)) return tag;
  const exact = SUPPORTED_LANGUAGES.find((l) => l.toLowerCase() === tag.toLowerCase());
  if (exact) return exact;
  const base = tag.split("-")[0].toLowerCase();
  return SUPPORTED_LANGUAGES.find((l) => l.toLowerCase() === base) ?? "en";
}

const resources = loadResources();

void i18n.use(initReactI18next).init({
  lng: detectLanguage(typeof navigator === "undefined" ? undefined : navigator.language),
  fallbackLng: "en",
  initAsync: false,
  ns: Object.keys(resources.en ?? {}),
  defaultNS: "common",
  resources,
  interpolation: { escapeValue: false },
});

export default i18n;
