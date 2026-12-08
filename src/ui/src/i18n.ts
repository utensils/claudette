import i18n from "i18next";
import { initReactI18next } from "react-i18next";
import commonEn from "./locales/en/common.json";
import settingsEn from "./locales/en/settings.json";
import chatEn from "./locales/en/chat.json";
import modalsEn from "./locales/en/modals.json";
import sidebarEn from "./locales/en/sidebar.json";
import schedulerEn from "./locales/en/scheduler.json";
import commonEs from "./locales/es/common.json";
import settingsEs from "./locales/es/settings.json";
import chatEs from "./locales/es/chat.json";
import modalsEs from "./locales/es/modals.json";
import sidebarEs from "./locales/es/sidebar.json";
import commonPtBr from "./locales/pt-BR/common.json";
import settingsPtBr from "./locales/pt-BR/settings.json";
import chatPtBr from "./locales/pt-BR/chat.json";
import modalsPtBr from "./locales/pt-BR/modals.json";
import sidebarPtBr from "./locales/pt-BR/sidebar.json";
import commonJa from "./locales/ja/common.json";
import settingsJa from "./locales/ja/settings.json";
import chatJa from "./locales/ja/chat.json";
import modalsJa from "./locales/ja/modals.json";
import sidebarJa from "./locales/ja/sidebar.json";
import commonZhCn from "./locales/zh-CN/common.json";
import settingsZhCn from "./locales/zh-CN/settings.json";
import chatZhCn from "./locales/zh-CN/chat.json";
import modalsZhCn from "./locales/zh-CN/modals.json";
import sidebarZhCn from "./locales/zh-CN/sidebar.json";
import schedulerEs from "./locales/es/scheduler.json";
import schedulerPtBr from "./locales/pt-BR/scheduler.json";
import schedulerJa from "./locales/ja/scheduler.json";
import schedulerZhCn from "./locales/zh-CN/scheduler.json";
import commonDe from "./locales/de/common.json";
import settingsDe from "./locales/de/settings.json";
import chatDe from "./locales/de/chat.json";
import modalsDe from "./locales/de/modals.json";
import sidebarDe from "./locales/de/sidebar.json";
import schedulerDe from "./locales/de/scheduler.json";
import commonFr from "./locales/fr/common.json";
import settingsFr from "./locales/fr/settings.json";
import chatFr from "./locales/fr/chat.json";
import modalsFr from "./locales/fr/modals.json";
import sidebarFr from "./locales/fr/sidebar.json";
import schedulerFr from "./locales/fr/scheduler.json";
import dashboardEn from "./locales/en/dashboard.json";
import dashboardEs from "./locales/es/dashboard.json";
import dashboardPtBr from "./locales/pt-BR/dashboard.json";
import dashboardJa from "./locales/ja/dashboard.json";
import dashboardZhCn from "./locales/zh-CN/dashboard.json";
import dashboardDe from "./locales/de/dashboard.json";
import dashboardFr from "./locales/fr/dashboard.json";
import factoryEn from "./locales/en/factory.json";
import factoryRecipeEn from "./locales/en/factoryRecipe.json";
import factoryEs from "./locales/es/factory.json";
import factoryRecipeEs from "./locales/es/factoryRecipe.json";
import factoryPtBr from "./locales/pt-BR/factory.json";
import factoryRecipePtBr from "./locales/pt-BR/factoryRecipe.json";
import factoryJa from "./locales/ja/factory.json";
import factoryRecipeJa from "./locales/ja/factoryRecipe.json";
import factoryZhCn from "./locales/zh-CN/factory.json";
import factoryRecipeZhCn from "./locales/zh-CN/factoryRecipe.json";
import factoryDe from "./locales/de/factory.json";
import factoryRecipeDe from "./locales/de/factoryRecipe.json";
import factoryFr from "./locales/fr/factory.json";
import factoryRecipeFr from "./locales/fr/factoryRecipe.json";

export const SUPPORTED_LANGUAGES = ["en", "es", "pt-BR", "ja", "zh-CN", "de", "fr"] as const;
export type SupportedLanguage = (typeof SUPPORTED_LANGUAGES)[number];

export function isSupportedLanguage(lang: string): lang is SupportedLanguage {
  return (SUPPORTED_LANGUAGES as readonly string[]).includes(lang);
}

void i18n.use(initReactI18next).init({
  lng: "en",
  fallbackLng: "en",
  initAsync: false,
  ns: [
    "common",
    "settings",
    "chat",
    "modals",
    "sidebar",
    "scheduler",
    "dashboard",
    "factory",
    "factoryRecipe",
  ],
  defaultNS: "common",
  resources: {
    en: {
      common: commonEn,
      settings: settingsEn,
      chat: chatEn,
      modals: modalsEn,
      sidebar: sidebarEn,
      scheduler: schedulerEn,
      dashboard: dashboardEn,
      factory: factoryEn,
      factoryRecipe: factoryRecipeEn,
    },
    es: {
      common: commonEs,
      settings: settingsEs,
      chat: chatEs,
      modals: modalsEs,
      sidebar: sidebarEs,
      scheduler: schedulerEs,
      dashboard: dashboardEs,
      factory: factoryEs,
      factoryRecipe: factoryRecipeEs,
    },
    "pt-BR": {
      common: commonPtBr,
      settings: settingsPtBr,
      chat: chatPtBr,
      modals: modalsPtBr,
      sidebar: sidebarPtBr,
      scheduler: schedulerPtBr,
      dashboard: dashboardPtBr,
      factory: factoryPtBr,
      factoryRecipe: factoryRecipePtBr,
    },
    ja: {
      common: commonJa,
      settings: settingsJa,
      chat: chatJa,
      modals: modalsJa,
      sidebar: sidebarJa,
      scheduler: schedulerJa,
      dashboard: dashboardJa,
      factory: factoryJa,
      factoryRecipe: factoryRecipeJa,
    },
    "zh-CN": {
      common: commonZhCn,
      settings: settingsZhCn,
      chat: chatZhCn,
      modals: modalsZhCn,
      sidebar: sidebarZhCn,
      scheduler: schedulerZhCn,
      dashboard: dashboardZhCn,
      factory: factoryZhCn,
      factoryRecipe: factoryRecipeZhCn,
    },
    de: {
      common: commonDe,
      settings: settingsDe,
      chat: chatDe,
      modals: modalsDe,
      sidebar: sidebarDe,
      scheduler: schedulerDe,
      dashboard: dashboardDe,
      factory: factoryDe,
      factoryRecipe: factoryRecipeDe,
    },
    fr: {
      common: commonFr,
      settings: settingsFr,
      chat: chatFr,
      modals: modalsFr,
      sidebar: sidebarFr,
      scheduler: schedulerFr,
      dashboard: dashboardFr,
      factory: factoryFr,
      factoryRecipe: factoryRecipeFr,
    },
  },
  interpolation: {
    escapeValue: false,
  },
});

export default i18n;
