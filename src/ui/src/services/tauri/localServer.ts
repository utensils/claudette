import { invoke } from "@tauri-apps/api/core";

export interface LocalServerInfo {
  running: boolean;
  connection_string: string | null;
  /** Role the next device to pair gets; null when sharing is off. */
  pairing_role: string | null;
}

export function startLocalServer(): Promise<LocalServerInfo> {
  return invoke("start_local_server");
}

export function stopLocalServer(): Promise<void> {
  return invoke("stop_local_server");
}

export function getLocalServerStatus(): Promise<LocalServerInfo> {
  return invoke("get_local_server_status");
}

/** New pairing token; revokes every paired device (restarts sharing if on). */
export function resetLocalServerPairing(): Promise<LocalServerInfo> {
  return invoke("reset_local_server_pairing");
}

/** Roles a paired device can hold, lowest first (host-enforced). */
export const REMOTE_ROLES = [
  "viewer",
  "collaborator",
  "approver",
  "operator",
  "owner",
] as const;

export type RemoteRole = (typeof REMOTE_ROLES)[number];

/** A device paired with this machine. Never carries its session token. */
export interface PairedDevice {
  /** Stable, non-secret id (a hash prefix of the session token). */
  id: string;
  name: string;
  /** Usually a `RemoteRole`; a role written by a newer build is kept as is. */
  role: string;
  created_at: string;
  last_seen: string;
}

/** Emitted when pairing changes: a device paired (which uses up the
 *  connection string), a role changed, a device was revoked or seen. */
export const LOCAL_SERVER_PAIRING_CHANGED_EVENT = "local-server-pairing-changed";

/** Emitted when a device pairs; the payload is that `PairedDevice`. */
export const LOCAL_SERVER_DEVICE_PAIRED_EVENT = "local-server-device-paired";

export interface LocalServerPairingChanged {
  connection_string: string;
}

export function listLocalServerDevices(): Promise<PairedDevice[]> {
  return invoke("list_local_server_devices");
}

/** Change a device's role; it disconnects, and the new role applies when it reconnects. */
export function setLocalServerDeviceRole(
  id: string,
  role: RemoteRole,
): Promise<PairedDevice> {
  return invoke("set_local_server_device_role", { id, role });
}

/** Revoke one paired device; it disconnects and must pair again. */
export function revokeLocalServerDevice(id: string): Promise<void> {
  return invoke("revoke_local_server_device", { id });
}

/** Role the next device to pair gets. A change issues a new connection string. */
export function setLocalServerPairingRole(
  role: RemoteRole,
): Promise<LocalServerInfo> {
  return invoke("set_local_server_pairing_role", { role });
}
