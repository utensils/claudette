import type { StateCreator } from "zustand";
import { resolveUltrathinkEffort } from "../../components/chat/ultrathink";
import {
  appChatSendMessage,
  type AppChatContext,
  type AppChatStateSnapshot,
} from "../../services/tauri/appChat";
import type { AppState } from "../useAppStore";

/**
 * Dedicated synthetic session key used to plug Claudette Chat into the
 * workspace chat components' per-session Zustand slices (tool-group collapse
 * overrides, elapsed timer, model/reasoning selectors).
 */
export const APP_CHAT_SESSION_ID = "__claudette_app_chat__";

export const INITIAL_APP_CHAT_STATE: AppChatStateSnapshot = {
  messages: [],
  proposals: [],
  status: "idle",
  pending_question: null,
  streaming_text: "",
  streaming_thinking: "",
  active_tool_calls: [],
  error: null,
};

export interface AppChatSlice {
  appChat: AppChatStateSnapshot;
  // Both layouts share one in-memory draft, independent of backend snapshots.
  appChatDraft: string;
  appChatSending: boolean;
  setAppChatDraft: (text: string) => void;
  sendAppChatPrompt: (context: AppChatContext, starter?: string) => Promise<void>;
  setAppChatSnapshot: (snapshot: AppChatStateSnapshot) => void;
  appendAppChatDelta: (kind: "text" | "thinking", delta: string) => void;
  resetAppChatLocal: () => void;
}

export const createAppChatSlice: StateCreator<
  AppState,
  [],
  [],
  AppChatSlice
> = (set, get) => ({
  appChat: { ...INITIAL_APP_CHAT_STATE },
  appChatDraft: "",
  appChatSending: false,
  setAppChatDraft: (appChatDraft) => set({ appChatDraft }),
  sendAppChatPrompt: async (context, starter) => {
    const state = get();
    const { appChat, appChatDraft, appChatSending } = state;
    const content = (starter ?? appChatDraft).trim();
    if (!content || appChatSending || appChat.status === "running") return;

    const model = state.selectedModel[APP_CHAT_SESSION_ID] ?? null;
    const backendId = state.selectedModelProvider[APP_CHAT_SESSION_ID] ?? null;
    const thinkingEnabled = state.thinkingEnabled[APP_CHAT_SESSION_ID] ?? false;
    const rawEffort = resolveUltrathinkEffort(
      content,
      state.effortLevel[APP_CHAT_SESSION_ID],
    );
    const effort = rawEffort && rawEffort !== "auto" ? rawEffort : null;

    set({ appChatSending: true });
    try {
      await appChatSendMessage({
        content,
        context,
        backendId,
        model,
        thinkingEnabled,
        effort,
      });
      // A starter or a slow send must never consume a different draft.
      if (starter === undefined && get().appChatDraft === appChatDraft) {
        set({ appChatDraft: "" });
      }
    } finally {
      set({ appChatSending: false });
    }
  },
  setAppChatSnapshot: (snapshot) => {
    if (!snapshot || typeof snapshot !== "object") return;
    set({
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        ...snapshot,
      },
    });
  },
  appendAppChatDelta: (kind, delta) =>
    set((s) => {
      if (!delta) return s;
      if (kind === "thinking") {
        return {
          appChat: {
            ...s.appChat,
            streaming_thinking: s.appChat.streaming_thinking + delta,
          },
        };
      }
      return {
        appChat: {
          ...s.appChat,
          streaming_text: s.appChat.streaming_text + delta,
        },
      };
    }),
  resetAppChatLocal: () =>
    set({
      appChat: {
        ...INITIAL_APP_CHAT_STATE,
        messages: [],
        proposals: [],
        active_tool_calls: [],
      },
    }),
});
