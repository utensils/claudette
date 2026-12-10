// Mirrors `claudette::relay::control::RelayStatus` and the types it
// carries (snake_case, as serde writes them).

import type { RemoteConnectionInfo, RemoteInitialData } from "./remote";

export type RelayPhase =
  | "off"
  | "not_started"
  | "starting"
  | "signed_out"
  | "signing_in"
  | "awaiting_approval"
  | "confirm_account"
  | "enrolled";

export type RelayConnection = "offline" | "connecting" | "connected" | "reconnecting";

/** Why the socket stopped for good (`StopView` in `src/relay/control/status.rs`). */
export type RelayStopReason =
  | "device_revoked"
  | "not_enrolled"
  | "sign_in_required"
  | "incompatible"
  | "other";

export type RelayDeviceKind = "desktop" | "mobile" | "server";

export interface RelayFeatures {
  pipe: boolean;
  direct_wss: boolean;
  iroh: boolean;
  push: boolean;
  teams: boolean;
  oidc: boolean;
  invite_codes: boolean;
}

export interface RelayDiscovery {
  version: number;
  relay_versions: number[];
  server_version: string | null;
  features: RelayFeatures;
  oidc_display_name: string | null;
}

export interface RelayOnlineDevice {
  device_id: string;
  connectable: boolean;
  app_version: string | null;
  online_at: number;
}

export interface RelayOwnDevice {
  device_id: string;
  name: string;
  kind: RelayDeviceKind;
  fingerprint: string;
  is_self: boolean;
  online: RelayOnlineDevice | null;
}

export interface RelayAccount {
  account_id: string;
  display_name: string | null;
  fingerprint: string;
}

export interface RelaySignIn {
  browser_url: string;
  user_code: string;
  expires_in: number;
}

export interface RelayEnrolment {
  enrolment_id: string;
  account_fingerprint: string | null;
  expires_in: number;
}

export interface RelayPendingEnrolment {
  enrolment_id: string;
  device_id: string;
  kind: RelayDeviceKind;
  name: string;
  device_fingerprint: string;
  account_fingerprint: string;
}

export interface RelayTicket {
  ticket_id: string;
  code: string;
  qr_url: string;
  expires_in: number;
  /** When the ticket expires (Unix ms), stamped by the core when issued. */
  expires_at_ms: number;
}

export interface RelayUiError {
  code: string;
  message: string;
}

export interface RelayStatus {
  enabled: boolean;
  url: string;
  direct_connections: boolean;
  /** This device holds own-account data on some relay (Remove relay from this device applies). */
  local_account: boolean;
  phase: RelayPhase;
  relay: RelayDiscovery | null;
  device_id: string | null;
  device_fingerprint: string | null;
  account: RelayAccount | null;
  connection: RelayConnection;
  stop_reason: RelayStopReason | null;
  ready: boolean;
  devices: RelayOwnDevice[];
  sign_in: RelaySignIn | null;
  enrolment: RelayEnrolment | null;
  requests: RelayPendingEnrolment[];
  ticket: RelayTicket | null;
  error: RelayUiError | null;
  log_problem: RelayUiError | null;
}

export type RelayRevokeReason = "retired" | "lost" | "compromised";

export interface RelayConnectResult {
  connection: RemoteConnectionInfo;
  initial_data: RemoteInitialData | null;
}

/** A path a relayed session ran on (`claudette::model::RelayPathKind`). */
export type RelayPathKind = "pipe" | "direct" | "iroh";

export interface RelayPathTotals {
  path: RelayPathKind;
  sessions: number;
  duration_ms: number;
  bytes_in: number;
  bytes_out: number;
}

/** Path counters kept on this machine (issue 1130; `relay_path_stats`). */
export interface RelayPathStats {
  retention: { days: number; max_sessions: number };
  since_ms: number | null;
  sessions: number;
  host_sessions: number;
  guest_sessions: number;
  /** Always pipe, direct and iroh, in that order. */
  paths: RelayPathTotals[];
  upgrades: {
    offers: number;
    attempts: number;
    succeeded: number;
    failed: number;
    fallbacks: number;
  };
}
