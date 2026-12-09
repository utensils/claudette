import type commonEn from "../locales/en/common.json";
import type galleryEn from "../locales/en/gallery.json";
import type shellEn from "../locales/en/shell.json";
import type pairEn from "../locales/en/pair.json";
import type inboxEn from "../locales/en/inbox.json";
import type questionEn from "../locales/en/question.json";
import type planEn from "../locales/en/plan.json";
import type chatEn from "../locales/en/chat.json";
import type relayEn from "../locales/en/relay.json";

declare module "i18next" {
  interface CustomTypeOptions {
    defaultNS: "common";
    resources: {
      common: typeof commonEn;
      gallery: typeof galleryEn;
      shell: typeof shellEn;
      pair: typeof pairEn;
      inbox: typeof inboxEn;
      question: typeof questionEn;
      plan: typeof planEn;
      chat: typeof chatEn;
      relay: typeof relayEn;
    };
  }
}
