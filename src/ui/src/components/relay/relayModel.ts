// Pure helpers for the relay UI (settings section and "My machines").

import type { TFunction } from "i18next";
import type settingsEn from "../../locales/en/settings.json";
import type { RelayOwnDevice, RelayStatus, RelayStopReason, RelayUiError } from "../../types/relay";

type SettingsKey = keyof typeof settingsEn;

/** Error codes with their own message; other codes show the message Rust sent. */
const ERROR_KEYS = {
  invalid_url: "relay_error_invalid_url",
  not_a_relay: "relay_error_not_a_relay",
  unreachable: "relay_error_unreachable",
  unsupported_version: "relay_error_unsupported_version",
  feature_disabled: "relay_error_feature_disabled",
  invalid_invite: "relay_error_invalid_invite",
  invite_expired: "relay_error_invite_expired",
  login_expired: "relay_error_login_expired",
  login_denied: "relay_error_login_denied",
  invalid_ticket: "relay_error_invalid_ticket",
  ticket_expired: "relay_error_ticket_expired",
  enrolment_expired: "relay_error_enrolment_expired",
  enrolment_denied: "relay_error_enrolment_denied",
  device_known: "relay_error_device_known",
  too_many_tickets: "relay_error_too_many_tickets",
  rate_limited: "relay_error_rate_limited",
  clock_skew: "relay_error_clock_skew",
  identity_changed: "relay_error_identity_changed",
  device_log_rollback: "relay_error_device_log_rollback",
  device_log_unavailable: "relay_error_device_log_unavailable",
  device_log_invalid: "relay_error_device_log_invalid",
  device_revoked: "relay_error_device_revoked",
  access_revoked: "relay_error_access_revoked",
  ended_by_host: "relay_error_ended_by_host",
  not_enrolled: "relay_error_not_enrolled",
  not_connected: "relay_error_not_connected",
  timeout: "relay_error_timeout",
  device_offline: "relay_error_device_offline",
  not_reachable: "relay_error_not_reachable",
  connect_denied: "relay_error_connect_denied",
  host_busy: "relay_error_host_busy",
  handshake_failed: "relay_error_handshake_failed",
  keychain: "relay_error_keychain",
  keychain_item_left: "relay_error_keychain_item_left",
  too_many_pipes: "relay_error_too_many_pipes",
  quota_exceeded: "relay_error_quota_exceeded",
  sign_in_required: "relay_error_sign_in_required",
  // Client-side codes (`code` in src/relay/control/error.rs).
  relay_disabled: "relay_error_relay_disabled",
  protocol_error: "relay_error_protocol_error",
  mismatch: "relay_error_mismatch",
  first_contact: "relay_error_first_contact",
  database: "relay_error_database",
  closed: "relay_error_closed",
  no_pending_flow: "relay_error_no_pending_flow",
  unknown_request: "relay_error_unknown_request",
  unknown_device: "relay_error_unknown_device",
  connect_cancelled: "relay_error_connect_cancelled",
  invalid_request: "relay_error_invalid_request",
  request_changed: "relay_error_request_changed",
  fingerprint_bound: "relay_error_fingerprint_bound",
  team_check_pending: "relay_error_team_check_pending",
  team_invite_not_open: "relay_error_team_invite_not_open",
  team_unconfirmed: "relay_error_team_unconfirmed",
  team_not_waiting: "relay_error_team_not_waiting",
  scoped_role_too_high: "relay_error_scoped_role_too_high",
  // Person grants (issues 1126 and 1268): `GrantError` in src/relay/grants.rs.
  not_pinned: "relay_error_not_pinned",
  own_account: "relay_error_own_account",
  grant_fingerprint_mismatch: "relay_error_grant_fingerprint_mismatch",
  no_grant: "relay_error_no_grant",
  no_proposal: "relay_error_no_proposal",
  proposal_expired: "relay_error_proposal_expired",
  proposal_wrong_person: "relay_error_proposal_wrong_person",
  proposal_not_in_team: "relay_error_proposal_not_in_team",
  proposal_existing_member: "relay_error_proposal_existing_member",
  // Typed forget (issue 1268, D74): `contact_forget_binding` in src/relay/control/contacts.rs.
  served_key_differs: "relay_error_served_key_differs",
  fingerprint_not_served: "relay_error_fingerprint_not_served",
  unknown: "relay_error_unknown",
} as const satisfies Record<string, SettingsKey>;

function isRelayUiError(value: unknown): value is RelayUiError {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { code?: unknown }).code === "string" &&
    typeof (value as { message?: unknown }).message === "string"
  );
}

/** A rejected relay command's error, whatever shape it came in. */
export function toRelayUiError(error: unknown): RelayUiError {
  if (isRelayUiError(error)) return error;
  return { code: "unknown", message: String(error) };
}

/** The localized message for a relay error code. A code without its own
 *  message gets a localized fallback naming the code. */
export function relayErrorText(t: TFunction<"settings">, error: RelayUiError): string {
  const key = (ERROR_KEYS as Record<string, SettingsKey>)[error.code];
  return key ? String(t(key)) : String(t("relay_error_other", { code: error.code }));
}

/** What is wrong with this device's own account list. A changed identity
 *  gets its own text here: the shared one is about two fingerprints the
 *  user compared, and says nothing about what to do first. */
export function relayLogProblemText(t: TFunction<"settings">, problem: RelayUiError): string {
  if (problem.code === "identity_changed") return String(t("relay_log_problem_identity_changed"));
  return relayErrorText(t, problem);
}

/** Why connecting to a machine failed. The user compared no fingerprints
 *  here, so a changed identity is the relay's doing, not a mismatch. */
export function relayConnectErrorText(t: TFunction<"settings">, error: RelayUiError): string {
  if (error.code === "identity_changed") return String(t("relay_connect_identity_changed"));
  return relayErrorText(t, error);
}

/** The remote connection id of a relayed session to `deviceId`
 *  (matches `relay_connection_id` in `commands/relay.rs`). */
export function relayConnectionId(deviceId: string): string {
  return `relay:${deviceId}`;
}

/** The account's other devices, online ones first, then by name. */
export function otherDevices(status: RelayStatus | null): RelayOwnDevice[] {
  if (!status) return [];
  return status.devices
    .filter((d) => !d.is_self)
    .sort((a, b) => {
      const online = Number(!!b.online) - Number(!!a.online);
      return online !== 0 ? online : a.name.localeCompare(b.name);
    });
}

/** This device is the only one in the account's verified device list, so it
 *  cannot sign out (PROTOCOL §6.3 rule 8). An empty list says nothing. */
export function isOnlyDevice(status: RelayStatus): boolean {
  return status.devices.length === 1 && status.devices[0].is_self;
}

/** Online and accepting connect requests. */
export function isConnectable(device: RelayOwnDevice): boolean {
  return !!device.online?.connectable;
}

/** Whether the sidebar shows "My machines": enrolled, with another device. */
export function showMyMachines(status: RelayStatus | null): boolean {
  return status?.phase === "enrolled" && otherDevices(status).length > 0;
}

/** The name of the own device a relayed connection goes to, if any. */
export function relayConnectionName(
  status: RelayStatus | null,
  connectionId: string,
): string | null {
  return (
    status?.devices.find((d) => relayConnectionId(d.device_id) === connectionId)?.name ??
    null
  );
}

const STOP_LABEL: Record<RelayStopReason, SettingsKey> = {
  device_revoked: "relay_stopped_device_revoked",
  not_enrolled: "relay_stopped_not_enrolled",
  sign_in_required: "relay_stopped_sign_in_required",
  incompatible: "relay_stopped_incompatible",
  other: "relay_stopped_other",
};

/** What the status line says about the connection. */
export function connectionLabelKey(status: RelayStatus): SettingsKey {
  if (status.connection === "connected" && !status.ready) return "relay_connection_verifying";
  switch (status.connection) {
    case "connected":
      return "relay_connection_connected";
    case "connecting":
      return "relay_connection_connecting";
    case "reconnecting":
      return "relay_connection_reconnecting";
    case "refused":
      return "relay_connection_refused";
    default:
      return status.stop_reason ? STOP_LABEL[status.stop_reason] : "relay_connection_offline";
  }
}

/** Whole minutes left until `expiresAtMs` (Unix ms); 0 once it passed. */
export function minutesLeft(expiresAtMs: number, now: number): number {
  return Math.max(0, Math.ceil((expiresAtMs - now) / 60_000));
}
