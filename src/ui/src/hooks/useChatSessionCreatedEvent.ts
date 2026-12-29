import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { setSelectedChatSession } from "../services/tauri";
import { useAppStore } from "../stores/useAppStore";
import type { ChatSession } from "../types";

interface ChatSessionArchivedPayload {
  id: string;
  workspace_id: string;
}

export function useChatSessionCreatedEvent() {
  const focusedSessionId = useAppStore((s) =>
    s.selectedWorkspaceId
      ? (s.selectedSessionIdByWorkspaceId[s.selectedWorkspaceId] ?? null)
      : null,
  );

  useEffect(() => {
    const unlistenCreated = listen<ChatSession>("chat-session-created", (event) => {
      useAppStore.getState().addChatSession(event.payload);
    });
    const unlistenArchived = listen<ChatSessionArchivedPayload>(
      "chat-session-archived",
      (event) => {
        useAppStore.getState().removeChatSession(event.payload.id);
      },
    );

    return () => {
      unlistenCreated.then((fn) => fn());
      unlistenArchived.then((fn) => fn());
    };
  }, []);

  useEffect(() => {
    try {
      void setSelectedChatSession(focusedSessionId)?.catch(() => {});
    } catch {
      // Non-Tauri environment (e.g. unit tests without IPC mock).
    }
  }, [focusedSessionId]);
}
