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

/** `refused`: the relay keeps refusing the socket, which is retried slowly. */
export type RelayConnection =
  | "offline"
  | "connecting"
  | "connected"
  | "reconnecting"
  | "refused";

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
  /** Public pages and private links (§22). Off by default on a relay. */
  pages: boolean;
  /** Sharing documents through the mailbox (§21). */
  mailbox: boolean;
}

/** The discovery limits the UI reads (`Limits`; the core sends more). */
export interface RelayLimits {
  /** Longest page expiry the relay accepts, at most 30 days. */
  page_max_expiry_seconds: number;
  /** Longest share expiry the relay accepts, at most 30 days. */
  mailbox_max_expiry_seconds: number;
}

export interface RelayDiscovery {
  version: number;
  relay_versions: number[];
  server_version: string | null;
  features: RelayFeatures;
  limits: RelayLimits;
  oidc_display_name: string | null;
  /** `pages.content_origin` as the relay sent it, unchecked: the core
   *  hides pages when it is missing or unusable. */
  pages_content_origin: string | null;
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
  /** A log whose fingerprint contradicts the one a link bound: both, for
   *  the user to compare and forget the binding (issue 1268). */
  fingerprints?: { bound: string; served: string };
  /** An account the relay serves under another identity than the one this
   *  device verified (`identity_changed`, §6.7): both fingerprints. */
  identity?: { pinned: string; presented: string };
  /** With `share_unconfirmed`: the send that may be live, to withdraw. */
  send_id?: string;
}

/** Why the removal is offered outright (`RemovalOffer` in
 *  src/relay/control/status.rs): this device is out of its account but its
 *  data is still here, or the relay says it was removed. */
export type RelayRemovalOffer = "sign_out_unfinished" | "refused";

export interface RelayStatus {
  enabled: boolean;
  url: string;
  direct_connections: boolean;
  /** This device holds own-account data on some relay, or the relay refused its key as `device_known` (Remove relay from this device applies). */
  local_account: boolean;
  /** Set when that removal is the way out of the current state. */
  removal_offer: RelayRemovalOffer | null;
  phase: RelayPhase;
  relay: RelayDiscovery | null;
  device_id: string | null;
  device_fingerprint: string | null;
  account: RelayAccount | null;
  connection: RelayConnection;
  stop_reason: RelayStopReason | null;
  ready: boolean;
  devices: RelayOwnDevice[];
  /** Teams, team presence, invites and teammates (issue 1125). No secret. */
  teams: RelayTeamsSnapshot;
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

// ---- Teams and people (issues 1125, 1126 and 1128). Mirrors `src/relay/teams`,
// `src/relay/grants.rs`, `src/relay/control/contacts.rs` and
// `src-tauri/src/commands/relay_people.rs`.

export type RelayRole = "viewer" | "collaborator" | "approver" | "operator" | "owner";

/** How a teammate's pin was confirmed (`VerifiedBy`). */
export type RelayVerifiedBy = "link" | "compared" | "first_use";

export type RelayContactStatus =
  | { state: "pinned" }
  | { state: "identity_changed"; pinned_fingerprint: string; new_fingerprint: string }
  | {
      state: "refused";
      code: string;
      message: string;
      /** Set when a link binding blocks this teammate (issue 1268): the bound
       *  fingerprint and the one the relay serves. */
      bound_fingerprint?: string;
      served_fingerprint?: string;
    }
  | { state: "unavailable"; message: string };

export interface RelayContact {
  account_id: string;
  /** Supplied by the relay: unauthenticated. */
  display_name: string;
  fingerprint: string | null;
  status: RelayContactStatus;
  proposed_role: RelayRole | null;
  verified_by: RelayVerifiedBy | null;
}

export interface RelayTeamMember {
  account_id: string;
  display_name: string;
  is_self: boolean;
  is_owner: boolean;
}

export interface RelayTeamDevice {
  account_id: string;
  device_id: string;
  name: string;
  kind: RelayDeviceKind;
  fingerprint: string;
  own_account: boolean;
  is_self: boolean;
  online: RelayOnlineDevice | null;
}

export type RelayTeamPresence =
  | { state: "joining" }
  | { state: "joined" }
  | { state: "refused"; code: string };

export interface RelayTeam {
  team_id: string;
  name: string;
  owner_account_id: string | null;
  is_owner: boolean;
  members: RelayTeamMember[];
  devices: RelayTeamDevice[];
  presence: RelayTeamPresence;
}

export interface RelayPendingInvite {
  invite_id: string;
  team_id: string;
  name: string;
  inviter: { account_id: string; display_name: string };
}

/** A team the relay lists that this device does not recognise (D105). The
 *  names are the relay's. */
export interface RelayUnconfirmedTeam {
  team_id: string;
  name: string;
  owner_name: string | null;
  /** This account owns it: leaving hands it to the longest-standing member,
   *  or deletes it if `only_member`. */
  owned: boolean;
  only_member: boolean;
}

export interface RelayTeamsSnapshot {
  available: boolean;
  teams: RelayTeam[];
  /** Waiting for the user to confirm or leave them; not in `teams`. */
  unconfirmed: RelayUnconfirmedTeam[];
  /** This device knows no team yet: they may be confirmed together. */
  first_teams: boolean;
  invites: RelayPendingInvite[];
  contacts: RelayContact[];
  error: string | null;
}

/** An invite this device created. `url` holds a link's secret: show it
 *  once, copy it only on request, and never keep it in the store. */
export interface RelayInviteView {
  invite_id: string;
  team_id: string;
  url: string | null;
  expires_at_ms: number;
}

export interface RelayJoinedTeam {
  team_id: string;
  name: string;
  inviter_account_id: string;
  inviter_display_name: string;
  inviter_fingerprint: string;
  inviter_verified: boolean;
}

/** What a pasted link says, without its secret (`LinkPreview`). */
export interface RelayLinkPreview {
  invite_id: string;
  team_id: string;
  inviter_account_id: string;
  link_fingerprint: string;
  for_this_relay: boolean;
  bound_fingerprint: string | null;
  bound_confirmed: boolean;
  pinned_fingerprint: string | null;
}

export type RelayGrantTarget =
  | { kind: "workspace"; id: string }
  | { kind: "repository"; id: string };

export type RelayGrantScope =
  | { kind: "whole_machine" }
  | { kind: "targets"; targets: RelayGrantTarget[] };

export interface RelayPersonGrant {
  relay_origin: string;
  account_id: string;
  account_fingerprint: string;
  display_name: string | null;
  role: RelayRole;
  scope: RelayGrantScope;
  created_at: string;
  updated_at: string;
}

export interface RelayInviteProposal {
  invite_id: string;
  role: RelayRole;
  scope: RelayGrantScope;
  expires_at_ms: number;
  team_id: string | null;
  target_account_id: string | null;
  /** A team link's members when it was created (issue 1268): none of them can
   *  be the person who used it. `null` for targeted invites and for
   *  proposals written before this was recorded. */
  prior_member_ids: string[] | null;
}

/** What a live session may see (`remote_access::scope::Scope`). */
export type RelaySessionScope =
  | { kind: "machine" }
  | { kind: "granted"; workspaces: string[]; repositories: string[] }
  | { kind: "nothing" };

export interface RelaySessionSummary {
  session_id: string;
  guest_device_id: string;
  guest_account_id: string;
  device_name: string;
  device_fingerprint: string;
  account_fingerprint: string;
  role: RelayRole;
  scope: RelaySessionScope;
  own_account: boolean;
  attached: boolean;
  transport: "pipe" | "direct";
  started_at_ms: number;
}

export interface RelayJoinRequest {
  id: string;
  account_id: string;
  display_name: string;
  account_fingerprint: string;
  device_name: string;
  device_fingerprint: string;
  role: RelayRole;
  requested_at_ms: number;
}

/** `relay_list_people`: the host's grants, live sessions, waiting
 *  connects, the ask-before-join setting and open invite proposals. */
export interface RelayPeople {
  grants: RelayPersonGrant[];
  connected: RelaySessionSummary[];
  join_requests: RelayJoinRequest[];
  ask_before_join: boolean;
  proposals: RelayInviteProposal[];
}
