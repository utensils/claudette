import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  APP_CHAT_DELTA_EVENT,
  APP_CHAT_STATE_UPDATED_EVENT,
  appChatGetState,
  type AppChatDeltaPayload,
  type AppChatStateSnapshot,
} from "../services/tauri/appChat";
import { useAppStore } from "../stores/useAppStore";

/**
 * Hydrates the ephemeral Claudette Chat snapshot on mount and keeps it in sync
 * with `app-chat-state-updated` and `app-chat-delta` backend events.
 */
export function useAppChatStream(): void {
  useEffect(() => {
    let active = true;

    appChatGetState()
      .then((snapshot) => {
        if (!active) return;
        useAppStore.getState().setAppChatSnapshot(snapshot);
      })
      .catch(() => {
        // Ignore in headless/test environments without a Tauri runtime.
      });

    const unlistenStatePromise = listen<AppChatStateSnapshot>(
      APP_CHAT_STATE_UPDATED_EVENT,
      (event) => {
        if (!active) return;
        useAppStore.getState().setAppChatSnapshot(event.payload);
      },
    ).catch(() => () => {});

    const unlistenDeltaPromise = listen<AppChatDeltaPayload>(
      APP_CHAT_DELTA_EVENT,
      (event) => {
        if (!active) return;
        const { kind, delta } = event.payload;
        if (kind === "text" || kind === "thinking") {
          useAppStore.getState().appendAppChatDelta(kind, delta);
        }
      },
    ).catch(() => () => {});

    return () => {
      active = false;
      void unlistenStatePromise.then((unlisten) => unlisten());
      void unlistenDeltaPromise.then((unlisten) => unlisten());
    };
  }, []);
}
