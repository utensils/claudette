import { invoke } from "@tauri-apps/api/core";
import type {
  RelayConnectResult,
  RelayGrantScope,
  RelayInviteView,
  RelayJoinedTeam,
  RelayLinkPreview,
  RelayPeople,
  RelayPersonGrant,
  RelayRole,
} from "../../types/relay";

// Teams, teammates and the host's people (issues 1125, 1126 and 1128). Every
// command is local-only on the Rust side, and each rejects with a
// `RelayUiError` ({code, message}, plus both fingerprints when a link's
// binding contradicts an account's log).
// An invite link holds a secret: these wrappers never log or keep it.

/** Read a pasted invite link without redeeming it (no secret returned). */
export function relayInspectLink(link: string): Promise<RelayLinkPreview> {
  return invoke("relay_team_inspect_link", { link });
}

export function relayRedeemLink(link: string): Promise<RelayJoinedTeam> {
  return invoke("relay_team_redeem_link", { link });
}

/** "Forget the link's fingerprint" (D74): `fingerprint` is the one the
 *  person read out. Core acts only when it is the fingerprint the relay
 *  serves for them now, and then trusts it on this device as compared. */
export function relayForgetBinding(accountId: string, fingerprint: string): Promise<boolean> {
  return invoke("relay_contact_forget_binding", { accountId, fingerprint });
}

export function relayAcceptInvite(inviteId: string): Promise<RelayJoinedTeam> {
  return invoke("relay_team_accept_invite", { inviteId });
}

export function relayDeclineInvite(inviteId: string): Promise<void> {
  return invoke("relay_team_decline_invite", { inviteId });
}

/** Whether `fingerprint` is the teammate's; a match records "compared". */
export function relayCompareFingerprint(accountId: string, fingerprint: string): Promise<boolean> {
  return invoke("relay_contact_compare_fingerprint", { accountId, fingerprint });
}

/** Accept a teammate's changed identity after comparing the new fingerprint. */
export function relayReverifyContact(accountId: string, newFingerprint: string): Promise<void> {
  return invoke("relay_contact_reverify", { accountId, newFingerprint });
}

/** Invite by link (`accountId` null) or account, with the role and scope
 *  proposed for this machine. The reply's `url` is the only copy of the
 *  link's secret. */
export function relayInvite(
  teamId: string,
  accountId: string | null,
  role: RelayRole,
  scope: RelayGrantScope,
): Promise<RelayInviteView> {
  return invoke("relay_team_invite", { teamId, accountId, role, scope });
}

/** Re-read the teams in the background. Does nothing unless the relay client runs. */
export function relayRefreshTeams(): Promise<void> {
  return invoke("relay_teams_refresh");
}

export function relayCreateTeam(name: string): Promise<string> {
  return invoke("relay_team_create", { name });
}

/** Leave a team: on the relay, so on all of this account's devices. */
export function relayLeaveTeam(teamId: string): Promise<void> {
  return invoke("relay_team_leave", { teamId });
}

/** Confirm teams this device did not recognise, by the ids shown (D105). */
export function relayConfirmTeams(teamIds: string[]): Promise<void> {
  return invoke("relay_team_confirm", { teamIds });
}

export function relayShareDevice(teamId: string, shared: boolean): Promise<void> {
  return invoke("relay_team_share_device", { teamId, shared });
}

/** Open a teammate's shared device through the relay. */
export function relayConnectContact(accountId: string, deviceId: string): Promise<RelayConnectResult> {
  return invoke("relay_connect_contact", { accountId, deviceId });
}

// ---- The host's people (grants, connected sessions, join requests) ----

export function relayListPeople(): Promise<RelayPeople> {
  return invoke("relay_list_people");
}

export function relaySetPersonRole(accountId: string, role: RelayRole): Promise<RelayPersonGrant> {
  return invoke("relay_set_person_role", { accountId, role });
}

/** Remove a person's access; their sessions end and their agents stop. */
export function relayRemovePerson(accountId: string): Promise<boolean> {
  return invoke("relay_remove_person", { accountId });
}

export function relayEndSession(sessionId: string): Promise<boolean> {
  return invoke("relay_end_session", { sessionId });
}

export function relaySetAskBeforeJoin(enabled: boolean): Promise<void> {
  return invoke("relay_set_ask_before_join", { enabled });
}

export function relayAnswerJoinRequest(id: string, approve: boolean): Promise<boolean> {
  return invoke("relay_answer_join_request", { id, approve });
}

/** Turn an invite's proposal into a grant for the teammate who joined,
 *  after the user typed the `fingerprint` they read out. Core refuses
 *  anyone the invite was not for (issue 1268). */
export function relayConfirmInviteGrant(
  inviteId: string,
  accountId: string,
  fingerprint: string,
  displayName: string | null,
): Promise<RelayPersonGrant> {
  return invoke("relay_confirm_invite_grant", { inviteId, accountId, fingerprint, displayName });
}

/** Grant a teammate a role and scope after comparing `fingerprint`. */
export function relayGrantPerson(
  accountId: string,
  fingerprint: string,
  role: RelayRole,
  scope: RelayGrantScope,
  displayName: string | null,
): Promise<RelayPersonGrant> {
  return invoke("relay_grant_person", { accountId, fingerprint, role, scope, displayName });
}

/** Drop an invite's proposal without granting anything. */
export function relayDismissProposal(inviteId: string): Promise<boolean> {
  return invoke("relay_dismiss_invite_proposal", { inviteId });
}
