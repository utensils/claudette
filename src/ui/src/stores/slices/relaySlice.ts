import type { StateCreator } from "zustand";
import type { RelayStatus } from "../../types/relay";
import type { AppState } from "../useAppStore";

export interface RelaySlice {
  /** The relay's status from Rust; null until first read. */
  relayStatus: RelayStatus | null;
  setRelayStatus: (status: RelayStatus) => void;
  /** Own devices a relayed connect is in flight to. */
  relayConnectingIds: string[];
  setRelayConnecting: (deviceId: string, connecting: boolean) => void;
}

export const createRelaySlice: StateCreator<AppState, [], [], RelaySlice> = (set) => ({
  relayStatus: null,
  setRelayStatus: (status) => set({ relayStatus: status }),
  relayConnectingIds: [],
  setRelayConnecting: (deviceId, connecting) =>
    set((s) => {
      const has = s.relayConnectingIds.includes(deviceId);
      if (has === connecting) return s;
      return {
        relayConnectingIds: connecting
          ? [...s.relayConnectingIds, deviceId]
          : s.relayConnectingIds.filter((id) => id !== deviceId),
      };
    }),
});
