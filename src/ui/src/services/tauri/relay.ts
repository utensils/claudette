import { invoke } from "@tauri-apps/api/core";
import type {
  RelayConnectResult,
  RelayPathStats,
  RelayRevokeReason,
  RelaySignIn,
  RelayStatus,
  RelayTicket,
} from "../../types/relay";

// Relay settings, sign-in, enrolment and own devices. Failures reject with
// a `RelayUiError` ({code, message}); see `relayModel.ts`.

/** The current status. Never starts anything (safe at launch). */
export function getRelayStatus(): Promise<RelayStatus> {
  return invoke("relay_get_status");
}

/** Start the client if the relay is enabled (keychain, network). */
export function startRelay(): Promise<RelayStatus> {
  return invoke("relay_start");
}

export function setRelayEnabled(enabled: boolean): Promise<RelayStatus> {
  return invoke("relay_set_enabled", { enabled });
}

export function setRelayUrl(url: string): Promise<RelayStatus> {
  return invoke("relay_set_url", { url });
}

export function setRelayDirectConnections(enabled: boolean): Promise<RelayStatus> {
  return invoke("relay_set_direct_connections", { enabled });
}

export function clearRelayError(): Promise<void> {
  return invoke("relay_clear_error");
}

export function relaySignInWithInvite(code: string, displayName: string): Promise<void> {
  return invoke("relay_sign_in_invite", { code, displayName });
}

export function relayStartOidc(): Promise<RelaySignIn> {
  return invoke("relay_start_oidc");
}

/** Redeem an enrolment code or link shown by another device. */
export function relayRedeem(code: string): Promise<void> {
  return invoke("relay_redeem", { code });
}

/** The user's answer to "do the account fingerprints match?". */
export function relayConfirmAccount(matches: boolean): Promise<void> {
  return invoke("relay_confirm_account", { matches });
}

export function relayCancelFlow(): Promise<void> {
  return invoke("relay_cancel_flow");
}

export function relayCreateTicket(server: boolean): Promise<RelayTicket> {
  return invoke("relay_create_ticket", { server });
}

export function relayRevokeTicket(): Promise<void> {
  return invoke("relay_revoke_ticket");
}

/** Approve a device after the user confirmed its fingerprint. `deviceId`
 *  is the device shown; the core refuses if the request no longer matches. */
export function relayApproveRequest(enrolmentId: string, deviceId: string): Promise<void> {
  return invoke("relay_approve_request", { enrolmentId, deviceId });
}

export function relayDenyRequest(enrolmentId: string, deviceId: string): Promise<void> {
  return invoke("relay_deny_request", { enrolmentId, deviceId });
}

export function relayRevokeDevice(
  deviceId: string,
  reason: RelayRevokeReason,
): Promise<void> {
  return invoke("relay_revoke_device", { deviceId, reason });
}

export function relaySignOut(): Promise<void> {
  return invoke("relay_sign_out");
}

/** "Remove relay from this device": local only, works offline. */
export function relayRemoveHere(): Promise<void> {
  return invoke("relay_remove_here");
}

/** Open a relayed session to one of the account's devices. */
export function relayConnectDevice(deviceId: string): Promise<RelayConnectResult> {
  return invoke("relay_connect_device", { deviceId });
}

/** Which path relayed sessions ran on, counted on this machine only. */
export function getRelayPathStats(): Promise<RelayPathStats> {
  return invoke("relay_path_stats");
}
