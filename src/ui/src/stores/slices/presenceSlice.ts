import type { StateCreator } from "zustand";
import type { PresenceParticipant } from "../../types/presence";
import type { AppState } from "../useAppStore";

export interface PresenceSlice {
  /** Who is in each workspace, by workspace id (local and remote ids are
   *  UUIDs, so they never collide). From `workspace-presence` events and
   *  the answers to this window's own reports. */
  workspacePresence: Record<string, PresenceParticipant[]>;
  setWorkspacePresence: (workspaceId: string, participants: PresenceParticipant[]) => void;
  /** This window's participant key on each remote connection, so it can
   *  leave itself out of what it shows. */
  presenceSelfKeys: Record<string, string>;
  setPresenceSelfKey: (connectionId: string, key: string) => void;
  /** Forget a connection's presence (it closed). */
  clearConnectionPresence: (connectionId: string, workspaceIds: string[]) => void;
}

export const createPresenceSlice: StateCreator<AppState, [], [], PresenceSlice> = (set) => ({
  workspacePresence: {},
  setWorkspacePresence: (workspaceId, participants) =>
    set((s) => ({
      workspacePresence: { ...s.workspacePresence, [workspaceId]: participants },
    })),
  presenceSelfKeys: {},
  setPresenceSelfKey: (connectionId, key) =>
    set((s) =>
      s.presenceSelfKeys[connectionId] === key
        ? s
        : { presenceSelfKeys: { ...s.presenceSelfKeys, [connectionId]: key } },
    ),
  clearConnectionPresence: (connectionId, workspaceIds) =>
    set((s) => {
      const workspacePresence = { ...s.workspacePresence };
      for (const id of workspaceIds) delete workspacePresence[id];
      const presenceSelfKeys = { ...s.presenceSelfKeys };
      delete presenceSelfKeys[connectionId];
      return { workspacePresence, presenceSelfKeys };
    }),
});
