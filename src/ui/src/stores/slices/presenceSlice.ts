import type { StateCreator } from "zustand";
import type { PresenceParticipant } from "../../types/presence";
import type { AppState } from "../useAppStore";

export interface PresenceSlice {
  /** Who is in each workspace, by workspace id (local and remote ids are
   *  UUIDs, so they never collide). From `workspace-presence` events and
   *  the answers to this window's own reports. A workspace nobody is in
   *  has no key. */
  workspacePresence: Record<string, PresenceParticipant[]>;
  /** Set (or, with no participants, clear) a workspace's presence. */
  setWorkspacePresence: (workspaceId: string, participants: PresenceParticipant[]) => void;
  /** A `workspace-presence` event: applied only for a workspace this
   *  window knows, so a host cannot fill the store with made-up ids. */
  receiveWorkspacePresence: (workspaceId: string, participants: PresenceParticipant[]) => void;
  /** This window's participant key on each remote connection, so it can
   *  leave itself out of what it shows. */
  presenceSelfKeys: Record<string, string>;
  setPresenceSelfKey: (connectionId: string, key: string) => void;
  /** Remote connections whose host records message authors (it serves
   *  presence, added with attribution). */
  attributingConnections: Record<string, true>;
  markAttributingConnection: (connectionId: string) => void;
  /** Messages this window sent, so they read as "you" whatever the host
   *  recorded. Client-only; never persisted. */
  sentHereMessageIds: Record<string, true>;
  markSentHere: (messageId: string) => void;
}

export const createPresenceSlice: StateCreator<AppState, [], [], PresenceSlice> = (set, get) => ({
  workspacePresence: {},
  setWorkspacePresence: (workspaceId, participants) =>
    set((s) => {
      if (participants.length > 0) {
        return { workspacePresence: { ...s.workspacePresence, [workspaceId]: participants } };
      }
      if (!(workspaceId in s.workspacePresence)) return s;
      const rest = { ...s.workspacePresence };
      delete rest[workspaceId];
      return { workspacePresence: rest };
    }),
  receiveWorkspacePresence: (workspaceId, participants) => {
    const s = get();
    if (!s.workspaces.some((w) => w.id === workspaceId)) return;
    s.setWorkspacePresence(workspaceId, participants);
  },
  presenceSelfKeys: {},
  setPresenceSelfKey: (connectionId, key) =>
    set((s) =>
      s.presenceSelfKeys[connectionId] === key
        ? s
        : { presenceSelfKeys: { ...s.presenceSelfKeys, [connectionId]: key } },
    ),
  attributingConnections: {},
  markAttributingConnection: (connectionId) =>
    set((s) =>
      s.attributingConnections[connectionId]
        ? s
        : { attributingConnections: { ...s.attributingConnections, [connectionId]: true } },
    ),
  sentHereMessageIds: {},
  markSentHere: (messageId) =>
    set((s) =>
      s.sentHereMessageIds[messageId]
        ? s
        : { sentHereMessageIds: { ...s.sentHereMessageIds, [messageId]: true } },
    ),
});
