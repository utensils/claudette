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
import appChatEn from "./locales/en/appChat.json";
import appChatEs from "./locales/es/appChat.json";
import appChatPtBr from "./locales/pt-BR/appChat.json";
import appChatJa from "./locales/ja/appChat.json";
import appChatZhCn from "./locales/zh-CN/appChat.json";
import appChatDe from "./locales/de/appChat.json";
import appChatFr from "./locales/fr/appChat.json";
import documentsEn from "./locales/en/documents.json";
import documentsFr from "./locales/fr/documents.json";
import factoryEn from "./locales/en/factory.json";
import factoryRecipeEn from "./locales/en/factoryRecipe.json";
import factoryOverviewEn from "./locales/en/factoryOverview.json";
import factoryDetailEn from "./locales/en/factoryDetail.json";
import factoryPortfolioEn from "./locales/en/factoryPortfolio.json";
import factoryStartEn from "./locales/en/factoryStart.json";
import factoryLoopEn from "./locales/en/factoryLoop.json";
import factorySettingsEn from "./locales/en/factorySettings.json";
import factoryEs from "./locales/es/factory.json";
import factoryRecipeEs from "./locales/es/factoryRecipe.json";
import factoryOverviewEs from "./locales/es/factoryOverview.json";
import factoryDetailEs from "./locales/es/factoryDetail.json";
import factoryPortfolioEs from "./locales/es/factoryPortfolio.json";
import factoryStartEs from "./locales/es/factoryStart.json";
import factoryLoopEs from "./locales/es/factoryLoop.json";
import factorySettingsEs from "./locales/es/factorySettings.json";
import factoryPtBr from "./locales/pt-BR/factory.json";
import factoryRecipePtBr from "./locales/pt-BR/factoryRecipe.json";
import factoryOverviewPtBr from "./locales/pt-BR/factoryOverview.json";
import factoryDetailPtBr from "./locales/pt-BR/factoryDetail.json";
import factoryPortfolioPtBr from "./locales/pt-BR/factoryPortfolio.json";
import factoryStartPtBr from "./locales/pt-BR/factoryStart.json";
import factoryLoopPtBr from "./locales/pt-BR/factoryLoop.json";
import factorySettingsPtBr from "./locales/pt-BR/factorySettings.json";
import factoryJa from "./locales/ja/factory.json";
import factoryRecipeJa from "./locales/ja/factoryRecipe.json";
import factoryOverviewJa from "./locales/ja/factoryOverview.json";
import factoryDetailJa from "./locales/ja/factoryDetail.json";
import factoryPortfolioJa from "./locales/ja/factoryPortfolio.json";
import factoryStartJa from "./locales/ja/factoryStart.json";
import factoryLoopJa from "./locales/ja/factoryLoop.json";
import factorySettingsJa from "./locales/ja/factorySettings.json";
import factoryZhCn from "./locales/zh-CN/factory.json";
import factoryRecipeZhCn from "./locales/zh-CN/factoryRecipe.json";
import factoryOverviewZhCn from "./locales/zh-CN/factoryOverview.json";
import factoryDetailZhCn from "./locales/zh-CN/factoryDetail.json";
import factoryPortfolioZhCn from "./locales/zh-CN/factoryPortfolio.json";
import factoryStartZhCn from "./locales/zh-CN/factoryStart.json";
import factoryLoopZhCn from "./locales/zh-CN/factoryLoop.json";
import factorySettingsZhCn from "./locales/zh-CN/factorySettings.json";
import factoryDe from "./locales/de/factory.json";
import factoryRecipeDe from "./locales/de/factoryRecipe.json";
import factoryOverviewDe from "./locales/de/factoryOverview.json";
import factoryDetailDe from "./locales/de/factoryDetail.json";
import factoryPortfolioDe from "./locales/de/factoryPortfolio.json";
import factoryStartDe from "./locales/de/factoryStart.json";
import factoryLoopDe from "./locales/de/factoryLoop.json";
import factorySettingsDe from "./locales/de/factorySettings.json";
import factoryFr from "./locales/fr/factory.json";
import factoryRecipeFr from "./locales/fr/factoryRecipe.json";
import factoryOverviewFr from "./locales/fr/factoryOverview.json";
import factoryDetailFr from "./locales/fr/factoryDetail.json";
import factoryPortfolioFr from "./locales/fr/factoryPortfolio.json";
import factoryStartFr from "./locales/fr/factoryStart.json";
import factoryLoopFr from "./locales/fr/factoryLoop.json";
import factorySettingsFr from "./locales/fr/factorySettings.json";
import workflowMapEn from "./locales/en/workflowMap.json";
import workflowRunEn from "./locales/en/workflowRun.json";
import workflowsEn from "./locales/en/workflows.json";
import workflowMapEs from "./locales/es/workflowMap.json";
import workflowRunEs from "./locales/es/workflowRun.json";
import workflowsEs from "./locales/es/workflows.json";
import workflowMapPtBr from "./locales/pt-BR/workflowMap.json";
import workflowRunPtBr from "./locales/pt-BR/workflowRun.json";
import workflowsPtBr from "./locales/pt-BR/workflows.json";
import workflowMapJa from "./locales/ja/workflowMap.json";
import workflowRunJa from "./locales/ja/workflowRun.json";
import workflowsJa from "./locales/ja/workflows.json";
import workflowMapZhCn from "./locales/zh-CN/workflowMap.json";
import workflowRunZhCn from "./locales/zh-CN/workflowRun.json";
import workflowsZhCn from "./locales/zh-CN/workflows.json";
import workflowMapDe from "./locales/de/workflowMap.json";
import workflowRunDe from "./locales/de/workflowRun.json";
import workflowsDe from "./locales/de/workflows.json";
import workflowMapFr from "./locales/fr/workflowMap.json";
import workflowRunFr from "./locales/fr/workflowRun.json";
import workflowsFr from "./locales/fr/workflows.json";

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
    "appChat",
    "documents",
    "factory",
    "factoryRecipe",
    "factoryOverview",
    "factoryDetail",
    "factoryPortfolio",
    "factoryStart",
    "factoryLoop",
    "factorySettings",
    "workflowMap",
    "workflowRun",
    "workflows",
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
      appChat: appChatEn,
      documents: documentsEn,
      factory: factoryEn,
      factoryRecipe: factoryRecipeEn,
      factoryOverview: factoryOverviewEn,
      factoryDetail: factoryDetailEn,
      factoryPortfolio: factoryPortfolioEn,
      factoryStart: factoryStartEn,
      factoryLoop: factoryLoopEn,
      factorySettings: factorySettingsEn,
      workflowMap: workflowMapEn,
      workflowRun: workflowRunEn,
      workflows: workflowsEn,
    },
    es: {
      common: commonEs,
      settings: settingsEs,
      chat: chatEs,
      modals: modalsEs,
      sidebar: sidebarEs,
      scheduler: schedulerEs,
      dashboard: dashboardEs,
      appChat: appChatEs,
      factory: factoryEs,
      factoryRecipe: factoryRecipeEs,
      factoryOverview: factoryOverviewEs,
      factoryDetail: factoryDetailEs,
      factoryPortfolio: factoryPortfolioEs,
      factoryStart: factoryStartEs,
      factoryLoop: factoryLoopEs,
      factorySettings: factorySettingsEs,
      workflowMap: workflowMapEs,
      workflowRun: workflowRunEs,
      workflows: workflowsEs,
    },
    "pt-BR": {
      common: commonPtBr,
      settings: settingsPtBr,
      chat: chatPtBr,
      modals: modalsPtBr,
      sidebar: sidebarPtBr,
      scheduler: schedulerPtBr,
      dashboard: dashboardPtBr,
      appChat: appChatPtBr,
      factory: factoryPtBr,
      factoryRecipe: factoryRecipePtBr,
      factoryOverview: factoryOverviewPtBr,
      factoryDetail: factoryDetailPtBr,
      factoryPortfolio: factoryPortfolioPtBr,
      factoryStart: factoryStartPtBr,
      factoryLoop: factoryLoopPtBr,
      factorySettings: factorySettingsPtBr,
      workflowMap: workflowMapPtBr,
      workflowRun: workflowRunPtBr,
      workflows: workflowsPtBr,
    },
    ja: {
      common: commonJa,
      settings: settingsJa,
      chat: chatJa,
      modals: modalsJa,
      sidebar: sidebarJa,
      scheduler: schedulerJa,
      dashboard: dashboardJa,
      appChat: appChatJa,
      factory: factoryJa,
      factoryRecipe: factoryRecipeJa,
      factoryOverview: factoryOverviewJa,
      factoryDetail: factoryDetailJa,
      factoryPortfolio: factoryPortfolioJa,
      factoryStart: factoryStartJa,
      factoryLoop: factoryLoopJa,
      factorySettings: factorySettingsJa,
      workflowMap: workflowMapJa,
      workflowRun: workflowRunJa,
      workflows: workflowsJa,
    },
    "zh-CN": {
      common: commonZhCn,
      settings: settingsZhCn,
      chat: chatZhCn,
      modals: modalsZhCn,
      sidebar: sidebarZhCn,
      scheduler: schedulerZhCn,
      dashboard: dashboardZhCn,
      appChat: appChatZhCn,
      factory: factoryZhCn,
      factoryRecipe: factoryRecipeZhCn,
      factoryOverview: factoryOverviewZhCn,
      factoryDetail: factoryDetailZhCn,
      factoryPortfolio: factoryPortfolioZhCn,
      factoryStart: factoryStartZhCn,
      factoryLoop: factoryLoopZhCn,
      factorySettings: factorySettingsZhCn,
      workflowMap: workflowMapZhCn,
      workflowRun: workflowRunZhCn,
      workflows: workflowsZhCn,
    },
    de: {
      common: commonDe,
      settings: settingsDe,
      chat: chatDe,
      modals: modalsDe,
      sidebar: sidebarDe,
      scheduler: schedulerDe,
      dashboard: dashboardDe,
      appChat: appChatDe,
      factory: factoryDe,
      factoryRecipe: factoryRecipeDe,
      factoryOverview: factoryOverviewDe,
      factoryDetail: factoryDetailDe,
      factoryPortfolio: factoryPortfolioDe,
      factoryStart: factoryStartDe,
      factoryLoop: factoryLoopDe,
      factorySettings: factorySettingsDe,
      workflowMap: workflowMapDe,
      workflowRun: workflowRunDe,
      workflows: workflowsDe,
    },
    fr: {
      common: commonFr,
      settings: settingsFr,
      chat: chatFr,
      modals: modalsFr,
      sidebar: sidebarFr,
      scheduler: schedulerFr,
      dashboard: dashboardFr,
      appChat: appChatFr,
      documents: documentsFr,
      factory: factoryFr,
      factoryRecipe: factoryRecipeFr,
      factoryOverview: factoryOverviewFr,
      factoryDetail: factoryDetailFr,
      factoryPortfolio: factoryPortfolioFr,
      factoryStart: factoryStartFr,
      factoryLoop: factoryLoopFr,
      factorySettings: factorySettingsFr,
      workflowMap: workflowMapFr,
      workflowRun: workflowRunFr,
      workflows: workflowsFr,
    },
  },
  interpolation: {
    escapeValue: false,
  },
});

export default i18n;
