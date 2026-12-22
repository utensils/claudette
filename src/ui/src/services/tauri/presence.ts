import { invoke } from "@tauri-apps/api/core";
import type { RemotePresenceReply, WorkspacePresence } from "../../types/presence";
import { sendRemoteCommand } from "./remote";

/** What this window is doing in a workspace. */
export interface PresenceReport {
  workspaceId: string;
  chatSessionId: string | null;
  typing: boolean;
  inTerminal: boolean;
}

/** Report the local user's presence in one of this machine's workspaces. */
export function reportLocalPresence(report: PresenceReport): Promise<WorkspacePresence> {
  return invoke("presence_report_local", {
    workspaceId: report.workspaceId,
    chatSessionId: report.chatSessionId,
    typing: report.typing,
    inTerminal: report.inTerminal,
  });
}

/** The local user shows none of this machine's workspaces any more. */
export function leaveLocalPresence(): Promise<void> {
  return invoke("presence_leave_local");
}

/** Report presence in a workspace of a remote machine. Hosts older than
 *  presence answer "Unknown method"; callers ignore that. */
export function reportRemotePresence(
  connectionId: string,
  report: PresenceReport,
): Promise<RemotePresenceReply> {
  return sendRemoteCommand(connectionId, "presence.update", {
    workspace_id: report.workspaceId,
    chat_session_id: report.chatSessionId,
    typing: report.typing,
    in_terminal: report.inTerminal,
  }) as Promise<RemotePresenceReply>;
}

/** Leave a remote machine's workspaces. */
export function leaveRemotePresence(connectionId: string): Promise<unknown> {
  return sendRemoteCommand(connectionId, "presence.leave", {});
}
