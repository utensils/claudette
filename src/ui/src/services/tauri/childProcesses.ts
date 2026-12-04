import { invoke } from "@tauri-apps/api/core";
import type { ChildProcessSnapshot } from "../../types/childProcesses";
import { sendRemoteCommand } from "./remote";

/** The current child-process snapshot for a chat (empty when idle). */
export function listChatChildProcesses(
  chatSessionId: string,
  connectionId: string | null,
): Promise<ChildProcessSnapshot> {
  if (connectionId) {
    return sendRemoteCommand(connectionId, "list_chat_child_processes", {
      chat_session_id: chatSessionId,
    }) as Promise<ChildProcessSnapshot>;
  }
  return invoke("list_chat_child_processes", { chatSessionId });
}
