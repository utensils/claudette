// Pure helpers for the People section, the invite flow and the host's
// "Connected people" control (issue 1128). Nothing here touches Tauri.

import type {
  RelayContact,
  RelayGrantScope,
  RelayInviteProposal,
  RelayLinkPreview,
  RelayPeople,
  RelayRole,
  RelaySessionSummary,
  RelayStatus,
  RelayTeam,
  RelayTeamDevice,
  RelayVerifiedBy,
} from "../../types/relay";

export const ALL_ROLES: readonly RelayRole[] = [
  "viewer",
  "collaborator",
  "approver",
  "operator",
  "owner",
];

/** The People section shows once this device is enrolled on a relay that
 *  offers teams. It reads only the relay status, so it is safe at launch. */
export function showPeople(status: RelayStatus | null): boolean {
  return status?.phase === "enrolled" && !!status.teams?.available;
}

/** Whether the host's people (grants, sessions) are worth reading: only
 *  once enrolled. Before that nothing is invoked and no timer runs. */
export function shouldLoadPeople(status: RelayStatus | null): boolean {
  return status?.phase === "enrolled";
}

/** A grant to chosen workspaces or repositories is Viewer at most (D67):
 *  agents and terminals are not confined to a workspace yet. */
export function isScoped(scope: RelayGrantScope): boolean {
  return scope.kind === "targets";
}

/** The roles the UI may offer for `scope`. */
export function rolesForScope(scope: RelayGrantScope): readonly RelayRole[] {
  return isScoped(scope) ? ["viewer"] : ALL_ROLES;
}

/** `role`, lowered to the highest role `scope` allows. */
export function clampRole(role: RelayRole, scope: RelayGrantScope): RelayRole {
  return rolesForScope(scope).includes(role) ? role : "viewer";
}

/** A scope is usable: the whole machine, or at least one target. */
export function scopeIsValid(scope: RelayGrantScope): boolean {
  return scope.kind === "whole_machine" || scope.targets.length > 0;
}

export type ContactBlock = "identity_changed" | "refused" | "unavailable" | null;

/** Why connecting to a teammate is blocked right now, if it is. A changed
 *  identity blocks until the user re-verifies it (§6.7). */
export function contactBlock(contact: RelayContact | undefined): ContactBlock {
  if (!contact) return "unavailable";
  switch (contact.status.state) {
    case "pinned":
      return null;
    case "identity_changed":
      return "identity_changed";
    case "refused":
      return "refused";
    default:
      return "unavailable";
  }
}

export function contactOf(status: RelayStatus | null, accountId: string): RelayContact | undefined {
  return status?.teams.contacts.find((c) => c.account_id === accountId);
}

/** Contacts whose identity changed: each shows a blocking warning. */
export function identityChanges(status: RelayStatus | null): RelayContact[] {
  return status?.teams.contacts.filter((c) => c.status.state === "identity_changed") ?? [];
}

export interface TeammateView {
  accountId: string;
  displayName: string;
  isOwner: boolean;
  contact: RelayContact | undefined;
  /** Devices this teammate shares with the team, online first. */
  devices: RelayTeamDevice[];
  online: boolean;
}

export interface TeamGroup {
  team: RelayTeam;
  /** Other members, online ones first, then by name. */
  teammates: TeammateView[];
}

/** Teams with their other members and the devices each shares. */
export function teamGroups(status: RelayStatus | null): TeamGroup[] {
  if (!status) return [];
  return status.teams.teams.map((team) => {
    const teammates = team.members
      .filter((m) => !m.is_self)
      .map((m) => {
        const devices = team.devices
          .filter((d) => d.account_id === m.account_id && !d.own_account)
          .sort((a, b) => Number(!!b.online) - Number(!!a.online) || a.name.localeCompare(b.name));
        return {
          accountId: m.account_id,
          displayName: m.display_name,
          isOwner: m.is_owner,
          contact: contactOf(status, m.account_id),
          devices,
          online: devices.some((d) => !!d.online),
        };
      })
      .sort(
        (a, b) =>
          Number(b.online) - Number(a.online) || a.displayName.localeCompare(b.displayName),
      );
    return { team, teammates };
  });
}

/** How many teammates have a device online, across teams (each once). */
export function onlineCount(groups: TeamGroup[]): number {
  const online = new Set<string>();
  for (const g of groups) for (const m of g.teammates) if (m.online) online.add(m.accountId);
  return online.size;
}

const VERIFIED_KEYS = {
  link: "people_verified_link",
  compared: "people_verified_compared",
  first_use: "people_verified_first_use",
} as const satisfies Record<RelayVerifiedBy, string>;

export function verifiedByKey(v: RelayVerifiedBy): (typeof VERIFIED_KEYS)[RelayVerifiedBy] {
  return VERIFIED_KEYS[v];
}

/** Open invite proposals this teammate may have joined through, for the
 *  host to confirm: a targeted invite for them first, then link invites
 *  for a team they are in. Nothing once they already hold a grant. */
export function proposalsFor(
  accountId: string,
  status: RelayStatus | null,
  people: RelayPeople | null,
  now: number,
): RelayInviteProposal[] {
  if (!status || !people) return [];
  if (people.grants.some((g) => g.account_id === accountId)) return [];
  const teams = new Set(
    status.teams.teams
      .filter((t) => t.members.some((m) => m.account_id === accountId))
      .map((t) => t.team_id),
  );
  const open = people.proposals.filter(
    (p) => p.expires_at_ms > now && p.team_id !== null && teams.has(p.team_id),
  );
  const targeted = open.filter((p) => p.target_account_id === accountId);
  const links = open.filter((p) => p.target_account_id === null);
  return [...targeted, ...links];
}

/** Whether a live session can see `workspaceId` (of `repositoryId`). */
export function sessionSeesWorkspace(
  session: RelaySessionSummary,
  workspaceId: string,
  repositoryId: string | null,
): boolean {
  switch (session.scope.kind) {
    case "machine":
      return true;
    case "granted":
      return (
        session.scope.workspaces.includes(workspaceId) ||
        (repositoryId !== null && session.scope.repositories.includes(repositoryId))
      );
    default:
      return false;
  }
}

/** People (not own devices) connected now who can see this workspace. */
export function connectedToWorkspace(
  people: RelayPeople | null,
  workspaceId: string,
  repositoryId: string | null,
): RelaySessionSummary[] {
  return (
    people?.connected.filter(
      (s) => !s.own_account && sessionSeesWorkspace(s, workspaceId, repositoryId),
    ) ?? []
  );
}

/** The display name for an account: the grant's, a teammate's, or the
 *  session's device name as a last resort. */
export function personName(
  accountId: string,
  status: RelayStatus | null,
  people: RelayPeople | null,
): string | null {
  const grant = people?.grants.find((g) => g.account_id === accountId);
  if (grant?.display_name) return grant.display_name;
  return contactOf(status, accountId)?.display_name ?? null;
}

/** The link names another fingerprint than one a passing redeem confirmed
 *  for its inviter: joining is refused until the binding is forgotten
 *  (mirrors `LinkPreview::conflicts`). */
export function bindingConflict(preview: RelayLinkPreview): boolean {
  return (
    preview.bound_confirmed &&
    preview.bound_fingerprint !== null &&
    preview.bound_fingerprint !== preview.link_fingerprint
  );
}
