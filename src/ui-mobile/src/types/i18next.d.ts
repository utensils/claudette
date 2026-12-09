import type commonEn from "../locales/en/common.json";
import type galleryEn from "../locales/en/gallery.json";

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "common";
    resources: {
      common: typeof commonEn;
      gallery: typeof galleryEn;
    };
  }
}
