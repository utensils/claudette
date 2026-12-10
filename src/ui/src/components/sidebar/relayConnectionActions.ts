import { disconnectRemote, relayConnectContact, relayConnectDevice } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { relayConnectionId } from "../relay/relayModel";
import { adoptConnection, dropConnectionState } from "./remoteConnectionActions";

/**
 * Relayed sessions to the account's own devices. Once open they are
 * ordinary remote connections (id `relay:<device_id>`), so the remote
 * sections, routing and event handling treat them like a paired server's;
 * they are never saved, so nothing reconnects them on its own.
 */

/** Connect to an own device through the relay. Rejects with a
 *  `RelayUiError`. */
export async function connectRelayDevice(deviceId: string): Promise<void> {
  const state = useAppStore.getState();
  state.setRelayConnecting(deviceId, true);
  try {
    const result = await relayConnectDevice(deviceId);
    adoptConnection(result.connection.id, result.initial_data);
  } finally {
    useAppStore.getState().setRelayConnecting(deviceId, false);
  }
}

export async function disconnectRelayDevice(deviceId: string): Promise<void> {
  const id = relayConnectionId(deviceId);
  await disconnectRemote(id);
  dropConnectionState(id);
}

/** Connect to a device a teammate shares with one of the account's teams.
 *  The core refuses while the teammate's identity changed. Rejects with a
 *  `RelayUiError`. */
export async function connectRelayContact(accountId: string, deviceId: string): Promise<void> {
  const state = useAppStore.getState();
  state.setRelayConnecting(deviceId, true);
  try {
    const result = await relayConnectContact(accountId, deviceId);
    adoptConnection(result.connection.id, result.initial_data);
  } finally {
    useAppStore.getState().setRelayConnecting(deviceId, false);
  }
}
