import type { DocumentChoice } from "../../documents/DocumentFrame";
import type { AppState } from "../../../stores/useAppStore";
import type { AddComposerDocRefResult } from "../../../stores/slices/composerDocRefsSlice";
import i18n from "../../../i18n";
import { useAppStore } from "../../../stores/useAppStore";
import { focusChatPrompt } from "../../../utils/focusTargets";
import { askTargetSession } from "./askAboutSelection";

/**
 * Choose clicked in the document pane (D2): a choice pill in the
 * composer of the chat beside the pane, the same session "Ask about this"
 * targets. Picking another option of the same block replaces the earlier
 * pill (D27). Never sends: the user does.
 *
 * Every field comes from the document and is untrusted. The frame has
 * already capped its length and refused control characters, and the pill
 * renders it as text; the worst a document can do is put a pill the user
 * can see and remove.
 */
export function chooseFromDocument(
  state: AppState,
  choice: DocumentChoice,
): AddComposerDocRefResult | "no_session" {
  const sessionId = askTargetSession(state);
  if (!sessionId) return "no_session";
  return state.addComposerChoice(sessionId, {
    optionId: choice.optionId,
    optionName: choice.optionName,
    caption: choice.caption,
    documentId: choice.documentId,
    version: choice.version,
  });
}

/** `DocumentPane`'s `onChoice`: add the pill, then focus the composer, or
 *  say why nothing was added. */
export function handleDocumentChoice(choice: DocumentChoice): void {
  const state = useAppStore.getState();
  const result = chooseFromDocument(state, choice);
  if (result === "added" || result === "duplicate") {
    focusChatPrompt();
  } else if (result === "no_session") {
    state.addToast(i18n.t("documents:ask.no_chat_for_choice"));
  } else if (result === "full") {
    state.addToast(i18n.t("documents:ask.too_many"));
  } else if (result === "invalid") {
    console.debug("[documents] a Choose pick was not added: the composer refused it");
  }
}
