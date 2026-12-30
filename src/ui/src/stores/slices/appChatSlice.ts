import type { StateCreator } from "zustand";
import type { AppChatStateSnapshot } from "../../services/tauri/appChat";
import type { AppState } from "../useAppStore";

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
  setAppChatSnapshot: (snapshot: AppChatStateSnapshot) => void;
  appendAppChatDelta: (kind: "text" | "thinking", delta: string) => void;
  resetAppChatLocal: () => void;
}

export const createAppChatSlice: StateCreator<
  AppState,
  [],
  [],
  AppChatSlice
> = (set) => ({
  appChat: { ...INITIAL_APP_CHAT_STATE },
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
