import type commonEn from "../locales/en/common.json";
import type settingsEn from "../locales/en/settings.json";
import type chatEn from "../locales/en/chat.json";
import type modalsEn from "../locales/en/modals.json";
import type sidebarEn from "../locales/en/sidebar.json";
import type schedulerEn from "../locales/en/scheduler.json";
import type dashboardEn from "../locales/en/dashboard.json";
import type factoryEn from "../locales/en/factory.json";
import type factoryRecipeEn from "../locales/en/factoryRecipe.json";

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
      factory: typeof factoryEn;
      factoryRecipe: typeof factoryRecipeEn;
    };
  }
}
