import type commonEn from "../locales/en/common.json";
import type settingsEn from "../locales/en/settings.json";
import type chatEn from "../locales/en/chat.json";
import type modalsEn from "../locales/en/modals.json";
import type sidebarEn from "../locales/en/sidebar.json";
import type schedulerEn from "../locales/en/scheduler.json";
import type dashboardEn from "../locales/en/dashboard.json";
import type appChatEn from "../locales/en/appChat.json";
import type documentsEn from "../locales/en/documents.json";
import type factoryEn from "../locales/en/factory.json";
import type factoryRecipeEn from "../locales/en/factoryRecipe.json";
import type factoryOverviewEn from "../locales/en/factoryOverview.json";
import type factoryDetailEn from "../locales/en/factoryDetail.json";
import type factoryPortfolioEn from "../locales/en/factoryPortfolio.json";
import type factoryStartEn from "../locales/en/factoryStart.json";
import type factoryLoopEn from "../locales/en/factoryLoop.json";
import type factorySettingsEn from "../locales/en/factorySettings.json";
import type workflowMapEn from "../locales/en/workflowMap.json";
import type workflowRunEn from "../locales/en/workflowRun.json";
import type workflowsEn from "../locales/en/workflows.json";

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "common";
    resources: {
      common: typeof commonEn;
      settings: typeof settingsEn;
      chat: typeof chatEn;
      modals: typeof modalsEn;
      sidebar: typeof sidebarEn;
      scheduler: typeof schedulerEn;
      dashboard: typeof dashboardEn;
      appChat: typeof appChatEn;
      documents: typeof documentsEn;
      factory: typeof factoryEn;
      factoryRecipe: typeof factoryRecipeEn;
      factoryOverview: typeof factoryOverviewEn;
      factoryDetail: typeof factoryDetailEn;
      factoryPortfolio: typeof factoryPortfolioEn;
      factoryStart: typeof factoryStartEn;
      factoryLoop: typeof factoryLoopEn;
      factorySettings: typeof factorySettingsEn;
      workflowMap: typeof workflowMapEn;
      workflowRun: typeof workflowRunEn;
      workflows: typeof workflowsEn;
    };
  }
}
