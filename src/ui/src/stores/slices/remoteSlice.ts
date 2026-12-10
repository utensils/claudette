import type { StateCreator } from "zustand";
import type {
  RemoteConnectionInfo,
  DiscoveredServer,
} from "../../types";
import type { RemoteInitialData } from "../../types/remote";
import type { Repository } from "../../types/repository";
import type { Workspace } from "../../types/workspace";
import type { McpStatusSnapshot } from "../../types/mcp";
import type { DetectedApp } from "../../types/apps";
import type { PairedDevice } from "../../services/tauri/localServer";
import type { AppState } from "../useAppStore";

export interface RemoteSlice {
  // Remote Connections
  remoteConnections: RemoteConnectionInfo[];
  discoveredServers: DiscoveredServer[];
  activeRemoteIds: string[];
  /** Saved connections with an automatic (re)connect attempt pending. */
  reconnectingRemoteIds: string[];
  setRemoteReconnecting: (id: string, reconnecting: boolean) => void;
  setRemoteConnections: (conns: RemoteConnectionInfo[]) => void;
  addRemoteConnection: (conn: RemoteConnectionInfo) => void;
  removeRemoteConnection: (id: string) => void;
  setDiscoveredServers: (servers: DiscoveredServer[]) => void;
  setActiveRemoteIds: (ids: string[]) => void;
  addActiveRemoteId: (id: string) => void;
  removeActiveRemoteId: (id: string) => void;
  mergeRemoteData: (connectionId: string, data: RemoteInitialData) => void;
  clearRemoteData: (connectionId: string) => void;
  /** Replace the local repositories, workspaces and default branches,
   *  keeping every paired server's rows. A remote connection can be
   *  adopted before the local initial load lands (e.g. on webview reload). */
  replaceLocalData: (data: {
    repositories: Repository[];
    workspaces: Workspace[];
    defaultBranches: Record<string, string>;
  }) => void;

  // Local Server
  localServerRunning: boolean;
  localServerConnectionString: string | null;
  setLocalServerRunning: (running: boolean) => void;
  setLocalServerConnectionString: (cs: string | null) => void;
  /** Role the next device to pair gets (null while sharing is off). */
  localServerPairingRole: string | null;
  setLocalServerPairingRole: (role: string | null) => void;
  /** Devices paired with this machine, refreshed on every pairing change. */
  localServerDevices: PairedDevice[];
  setLocalServerDevices: (devices: PairedDevice[]) => void;

  // MCP Status (per-repository)
  mcpStatus: Record<string, McpStatusSnapshot>;
  setMcpStatus: (repoId: string, snapshot: McpStatusSnapshot) => void;
  clearMcpStatus: (repoId: string) => void;

  // Detected Apps
  detectedApps: DetectedApp[];
  setDetectedApps: (apps: DetectedApp[]) => void;
}

export const createRemoteSlice: StateCreator<
  AppState,
  [],
  [],
  RemoteSlice
> = (set) => ({
  remoteConnections: [],
  discoveredServers: [],
  activeRemoteIds: [],
  reconnectingRemoteIds: [],
  setRemoteReconnecting: (id, reconnecting) =>
    set((s) => {
      const has = s.reconnectingRemoteIds.includes(id);
      if (has === reconnecting) return s;
      return {
        reconnectingRemoteIds: reconnecting
          ? [...s.reconnectingRemoteIds, id]
          : s.reconnectingRemoteIds.filter((rid) => rid !== id),
      };
    }),
  setRemoteConnections: (conns) => set({ remoteConnections: conns }),
  addRemoteConnection: (conn) =>
    set((s) => ({ remoteConnections: [...s.remoteConnections, conn] })),
  removeRemoteConnection: (id) =>
    set((s) => ({
      remoteConnections: s.remoteConnections.filter((c) => c.id !== id),
      activeRemoteIds: s.activeRemoteIds.filter((rid) => rid !== id),
      reconnectingRemoteIds: s.reconnectingRemoteIds.filter((rid) => rid !== id),
    })),
  setDiscoveredServers: (servers) => set({ discoveredServers: servers }),
  setActiveRemoteIds: (ids) => set({ activeRemoteIds: ids }),
  addActiveRemoteId: (id) =>
    set((s) => ({
      activeRemoteIds: s.activeRemoteIds.includes(id)
        ? s.activeRemoteIds
        : [...s.activeRemoteIds, id],
    })),
  removeActiveRemoteId: (id) =>
    set((s) => ({
      activeRemoteIds: s.activeRemoteIds.filter((rid) => rid !== id),
    })),
  mergeRemoteData: (connectionId, data) =>
    set((s) => {
      // Tag remote repos and workspaces with the connection ID, then merge.
      const taggedRepos = data.repositories.map((r) => ({
        ...r,
        remote_connection_id: connectionId,
      }));
      const taggedWorkspaces = data.workspaces.map((w) => ({
        ...w,
        remote_connection_id: connectionId,
      }));
      // Merge remote repo default branches so review-workflow prompts and any
      // other UI keyed off `defaultBranches[repo.id]` work for paired servers.
      // Prune using the repos *previously* stored for this connection so
      // entries for repos removed from the latest payload don't linger.
      const previousRemoteRepoIds = new Set(
        s.repositories
          .filter((r) => r.remote_connection_id === connectionId)
          .map((r) => r.id),
      );
      const prunedDefaults = Object.fromEntries(
        Object.entries(s.defaultBranches).filter(
          ([id]) => !previousRemoteRepoIds.has(id),
        ),
      );
      return {
        repositories: [
          ...s.repositories.filter(
            (r) => r.remote_connection_id !== connectionId,
          ),
          ...taggedRepos,
        ],
        workspaces: [
          ...s.workspaces.filter(
            (w) => w.remote_connection_id !== connectionId,
          ),
          ...taggedWorkspaces,
        ],
        defaultBranches: { ...prunedDefaults, ...data.default_branches },
      };
    }),
  clearRemoteData: (connectionId) =>
    set((s) => {
      const clearedRepoIds = new Set(
        s.repositories
          .filter((r) => r.remote_connection_id === connectionId)
          .map((r) => r.id),
      );
      const prunedDefaults = Object.fromEntries(
        Object.entries(s.defaultBranches).filter(([id]) => !clearedRepoIds.has(id)),
      );
      return {
        repositories: s.repositories.filter(
          (r) => r.remote_connection_id !== connectionId,
        ),
        workspaces: s.workspaces.filter(
          (w) => w.remote_connection_id !== connectionId,
        ),
        defaultBranches: prunedDefaults,
      };
    }),

  replaceLocalData: ({ repositories, workspaces, defaultBranches }) =>
    set((s) => {
      const remoteRepos = s.repositories.filter((r) => r.remote_connection_id);
      const remoteRepoIds = new Set(remoteRepos.map((r) => r.id));
      const remoteDefaults = Object.fromEntries(
        Object.entries(s.defaultBranches).filter(([id]) => remoteRepoIds.has(id)),
      );
      return {
        repositories: [
          ...repositories.map((r) => ({ ...r, remote_connection_id: null })),
          ...remoteRepos,
        ],
        workspaces: [
          ...workspaces.map((w) => ({ ...w, remote_connection_id: null })),
          ...s.workspaces.filter((w) => w.remote_connection_id),
        ],
        defaultBranches: { ...defaultBranches, ...remoteDefaults },
      };
    }),

  // Local Server
  localServerRunning: false,
  localServerConnectionString: null,
  setLocalServerRunning: (running) => set({ localServerRunning: running }),
  setLocalServerConnectionString: (cs) =>
    set({ localServerConnectionString: cs }),
  localServerPairingRole: null,
  setLocalServerPairingRole: (role) => set({ localServerPairingRole: role }),
  localServerDevices: [],
  setLocalServerDevices: (devices) => set({ localServerDevices: devices }),

  // MCP Status
  mcpStatus: {},
  setMcpStatus: (repoId, snapshot) =>
    set((state) => ({
      mcpStatus: { ...state.mcpStatus, [repoId]: snapshot },
    })),
  clearMcpStatus: (repoId) =>
    set((state) => {
      const { [repoId]: _, ...rest } = state.mcpStatus;
      return { mcpStatus: rest };
    }),

  // Detected Apps
  detectedApps: [],
  setDetectedApps: (apps) => set({ detectedApps: apps }),
});
