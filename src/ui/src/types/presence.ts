import type { MessageAuthor } from "./chat";

/** One person present in a workspace (Rust `claudette::presence::Participant`). */
export interface PresenceParticipant {
  /** Opaque and stable for the participant's session; "local" is the user at
   *  the machine that holds the workspace. */
  key: string;
  /** Null: the user at the machine that holds the workspace. */
  author: MessageAuthor | null;
  chat_session_id: string | null;
  typing: boolean;
  in_terminal: boolean;
}

/** The `workspace-presence` event payload. */
export interface WorkspacePresence {
  workspace_id: string;
  participants: PresenceParticipant[];
  /** Set on events forwarded from a remote machine. */
  remote_connection_id?: string;
}

/** What `presence.update` answers. */
export interface RemotePresenceReply {
  you: string;
  presence: WorkspacePresence;
}

/** The key of the user at the machine that holds a workspace. */
export const LOCAL_PRESENCE_KEY = "local";

/** How often a shown workspace is reported (Rust `REPORT_INTERVAL`). */
export const PRESENCE_REPORT_INTERVAL_MS = 10_000;

/** The least time between two "typing" reports. Typing fades on the host
 *  after 6 s without one (Rust `TYPING_TTL`). */
export const PRESENCE_TYPING_THROTTLE_MS = 2_500;
