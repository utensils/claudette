// Pure helpers for sharing a document, "Shared with me", public pages and
// private links (issue 1284). Nothing here touches Tauri.
//
// The gate that matters (D78): a share is only ever offered to a person whose
// fingerprint was confirmed by a link or a comparison. An account pinned on
// first use gets the compare step instead, never a send control. The core
// refuses the same (`not_verified`), so this is the UI keeping its promise,
// not the only check.

import type {
  RelayContact,
  RelayOwnDevice,
  RelayStatus,
  RelayTeam,
} from "../../../types/relay";
import type {
  RelayOutgoingPage,
  RelayShared,
} from "../../../types/relayDocuments";

const DAY_S = 24 * 60 * 60;

/** Sharing is offered: enrolled on a relay that advertises the mailbox. */
export function sharingOffered(status: RelayStatus | null): boolean {
  return status?.phase === "enrolled" && status.relay?.features.mailbox === true;
}

/** Public pages and private links are offered: enrolled on a relay that
 *  advertises pages with a content host. The core checks the host further
 *  and answers `feature_disabled` if it is unusable. */
export function pagesOffered(status: RelayStatus | null): boolean {
  return (
    status?.phase === "enrolled" &&
    status.relay?.features.pages === true &&
    !!status.relay.pages_content_origin
  );
}

/** Whether a person can be sent a share now, and if not, why.
 *  - `ready`: pinned, and confirmed by a link or a comparison.
 *  - `compare_first`: pinned on first use; compare fingerprints first.
 *  - the rest: blocked until the identity question is settled. */
export type PersonEligibility =
  | "ready"
  | "compare_first"
  | "identity_changed"
  | "refused"
  | "unavailable";

export function personEligibility(contact: RelayContact | undefined): PersonEligibility {
  if (!contact) return "unavailable";
  switch (contact.status.state) {
    case "pinned":
      break;
    case "identity_changed":
      return "identity_changed";
    case "refused":
      return "refused";
    default:
      return "unavailable";
  }
  if (contact.verified_by === "link" || contact.verified_by === "compared") return "ready";
  // First use (or not recorded): only a comparison makes it sendable.
  return contact.fingerprint ? "compare_first" : "unavailable";
}

export interface PersonChoice {
  accountId: string;
  /** Supplied by the relay: self-chosen and unauthenticated. */
  displayName: string;
  contact: RelayContact | undefined;
  eligibility: PersonEligibility;
}

export type TeamBlock = "joining" | "refused" | null;

export interface TeamChoice {
  team: RelayTeam;
  block: TeamBlock;
  /** Members who would receive it now. */
  receiving: PersonChoice[];
  /** Members pinned on first use: they receive nothing until compared. */
  needCompare: PersonChoice[];
  /** Members left out for another reason (identity changed, refused). */
  excluded: PersonChoice[];
}

export interface ShareRecipients {
  /** This account's other desktops (phones and servers have no viewer). */
  ownDesktops: RelayOwnDevice[];
  /** Everyone met through a team, by name. */
  people: PersonChoice[];
  teams: TeamChoice[];
}

function personOf(
  status: RelayStatus,
  accountId: string,
  fallbackName: string,
): PersonChoice {
  const contact = status.teams.contacts.find((c) => c.account_id === accountId);
  return {
    accountId,
    displayName: contact?.display_name || fallbackName,
    contact,
    eligibility: personEligibility(contact),
  };
}

const byName = (a: PersonChoice, b: PersonChoice) => a.displayName.localeCompare(b.displayName);

/** Everyone a share could go to, each with whether it can go now. */
export function shareRecipients(status: RelayStatus | null): ShareRecipients {
  if (!status) return { ownDesktops: [], people: [], teams: [] };
  const self = status.account?.account_id ?? null;
  const ownDesktops = status.devices
    .filter((d) => !d.is_self && d.kind === "desktop")
    .sort((a, b) => a.name.localeCompare(b.name));
  const people = status.teams.contacts
    .filter((c) => c.account_id !== self)
    .map((c) => personOf(status, c.account_id, c.display_name))
    .sort(byName);
  const teams = status.teams.teams.map((team): TeamChoice => {
    const members = team.members
      .filter((m) => !m.is_self && m.account_id !== self)
      .map((m) => personOf(status, m.account_id, m.display_name))
      .sort(byName);
    const block: TeamBlock =
      team.presence.state === "joined" ? null : team.presence.state === "refused" ? "refused" : "joining";
    return {
      team,
      block,
      receiving: members.filter((m) => m.eligibility === "ready"),
      needCompare: members.filter((m) => m.eligibility === "compare_first"),
      excluded: members.filter(
        (m) => m.eligibility !== "ready" && m.eligibility !== "compare_first",
      ),
    };
  });
  return { ownDesktops, people, teams };
}

/** What the person picked in the share dialog. */
export type ShareChoice =
  | { kind: "own_devices" }
  | { kind: "person"; accountId: string }
  | { kind: "team"; teamId: string };

/** The one gate in front of `relay_doc_share`: never true for a person who
 *  is not `ready` (in particular, never for a first-use account), nor for a
 *  team with nobody ready in it. */
export function canShareTo(choice: ShareChoice | null, recipients: ShareRecipients): boolean {
  if (choice === null) return false;
  switch (choice.kind) {
    case "own_devices":
      return recipients.ownDesktops.length > 0;
    case "person":
      return (
        recipients.people.find((p) => p.accountId === choice.accountId)?.eligibility === "ready"
      );
    case "team": {
      const team = recipients.teams.find((t) => t.team.team_id === choice.teamId);
      return !!team && team.block === null && team.receiving.length > 0;
    }
  }
}

/** The arguments `relay_doc_share` takes for a choice. */
export function shareTargetArgs(
  choice: ShareChoice,
): { kind: "own_devices" | "person" | "team"; id: string | null } {
  switch (choice.kind) {
    case "own_devices":
      return { kind: "own_devices", id: null };
    case "person":
      return { kind: "person", id: choice.accountId };
    case "team":
      return { kind: "team", id: choice.teamId };
  }
}

/** How a share went. A share that reached nobody comes back as a success
 *  with no `send_id`: that is a failure to the person. */
export type ShareOutcome = "sent" | "partial" | "none";

export function shareOutcome(shared: RelayShared): ShareOutcome {
  if (shared.send_id === null || shared.sent_to.length === 0) return "none";
  return shared.missed.length > 0 ? "partial" : "sent";
}

const MISSED_KEYS = {
  not_pinned: "share.missed_not_pinned",
  not_verified: "share.missed_not_verified",
  refused: "share.missed_refused",
  quarantined: "share.missed_quarantined",
  log_unavailable: "share.missed_log_unavailable",
  log_refused: "share.missed_log_refused",
  no_desktops: "share.missed_no_desktops",
  not_reachable: "share.missed_not_reachable",
  mailbox_full: "share.missed_mailbox_full",
  not_sent: "share.missed_not_sent",
  unconfirmed: "share.missed_unconfirmed",
} as const;

export type MissedKey = (typeof MISSED_KEYS)[keyof typeof MISSED_KEYS] | "share.missed_unknown";

export function missedReasonKey(reason: string): MissedKey {
  return (MISSED_KEYS as Record<string, MissedKey>)[reason] ?? "share.missed_unknown";
}

const SHARE_ERROR_KEYS = {
  feature_disabled: "share.error_feature_disabled",
  not_connected: "share.error_not_connected",
  not_enrolled: "share.error_not_enrolled",
  relay_disabled: "share.error_not_connected",
  network: "share.error_network",
  unreachable: "share.error_network",
  document_not_found: "share.error_document",
  version_not_found: "share.error_document",
  document_error: "share.error_document",
  invalid_document: "share.error_document",
  too_large: "share.error_too_large",
  item_too_large: "share.error_too_large",
  invalid_expiry: "share.error_expiry",
  quota_exceeded: "share.error_quota",
  mailbox_full: "share.error_mailbox_full",
  rate_limited: "share.error_rate_limited",
  not_found: "share.error_not_found",
  share_unconfirmed: "share.error_share_unconfirmed",
} as const;

export type ShareErrorKey =
  | (typeof SHARE_ERROR_KEYS)[keyof typeof SHARE_ERROR_KEYS]
  | "share.error_unknown";

/** A fixed string for every share error. The core's message is never shown. */
export function shareErrorKey(code: string): ShareErrorKey {
  return (SHARE_ERROR_KEYS as Record<string, ShareErrorKey>)[code] ?? "share.error_unknown";
}

const PAGE_ERROR_KEYS = {
  feature_disabled: "pages.error_feature_disabled",
  relay_disabled: "pages.error_not_connected",
  not_connected: "pages.error_not_connected",
  confirmation_required: "pages.error_confirmation_required",
  not_enrolled: "pages.error_not_enrolled",
  sign_in_required: "pages.error_not_enrolled",
  unknown_document: "pages.error_document",
  unknown_page: "pages.error_unknown_page",
  not_newer: "pages.error_not_newer",
  page_too_large: "pages.error_too_large",
  invalid_expiry: "pages.error_expiry",
  too_many_pages: "pages.error_too_many",
  page_taken_down: "pages.error_taken_down",
  publish_unconfirmed: "pages.error_unconfirmed",
  link_mismatch: "pages.error_link_mismatch",
  link_key_wrong: "pages.error_link_key_wrong",
  unreachable: "pages.error_network",
  rate_limited: "pages.error_rate_limited",
  database: "pages.error_database",
} as const;

export type PageErrorKey =
  | (typeof PAGE_ERROR_KEYS)[keyof typeof PAGE_ERROR_KEYS]
  | "pages.error_unknown";

/** A fixed string for every page error. The core's message is never shown:
 *  it can say "publish", which the UI never does (D79). */
export function pageErrorKey(code: string): PageErrorKey {
  return (PAGE_ERROR_KEYS as Record<string, PageErrorKey>)[code] ?? "pages.error_unknown";
}

/** The `code` of a rejected relay command, or `"other"`. */
export function errorCode(e: unknown): string {
  if (typeof e === "object" && e !== null && "code" in e) {
    const code = (e as { code: unknown }).code;
    if (typeof code === "string") return code;
  }
  return "other";
}

/** Expiry choices, in seconds, up to what the relay accepts. */
export const EXPIRY_DAYS = [1, 7, 30] as const;
export const DEFAULT_EXPIRY_S = 7 * DAY_S;

export function expiryChoices(maxSeconds: number | undefined): number[] {
  const max = maxSeconds && maxSeconds > 0 ? maxSeconds : 30 * DAY_S;
  const choices: number[] = EXPIRY_DAYS.map((d) => d * DAY_S).filter((s) => s <= max);
  return choices.length > 0 ? choices : [max];
}

/** The default expiry: 7 days, or the longest the relay allows if less. */
export function defaultExpiry(choices: number[]): number {
  return choices.includes(DEFAULT_EXPIRY_S) ? DEFAULT_EXPIRY_S : choices[choices.length - 1];
}

/** The expiry an update starts from: an update restarts it from now, so
 *  default to the largest choice that does not outlive what the page has
 *  left, and never below the smallest choice (1 day). */
export function updateExpiryDefault(choices: number[], expiresAtMs: number, nowMs: number): number {
  const remaining = Math.max(0, (expiresAtMs - nowMs) / 1000);
  const fitting = choices.filter((c) => c <= remaining);
  return fitting.length > 0 ? fitting[fitting.length - 1] : choices[0];
}

export function expiryDays(seconds: number): number {
  return Math.max(1, Math.round(seconds / DAY_S));
}

/** A page of this document, newest version first. */
export function pagesOfDocument(
  pages: RelayOutgoingPage[],
  documentId: string,
): RelayOutgoingPage[] {
  return pages
    .filter((p) => p.document_id === documentId)
    .sort((a, b) => b.document_version - a.document_version || b.revision - a.revision);
}

/** Whether a page can be updated to `version`: live, and older. */
export function canUpdatePage(page: RelayOutgoingPage, version: number | null): boolean {
  return page.state === "live" && version !== null && version > page.document_version;
}

/** "Expires" or "expired", and the date, for an expiry label. */
export function expiryLabel(
  expiresAtMs: number,
  nowMs: number,
  locale: string,
): { expired: boolean; date: string } {
  return {
    expired: expiresAtMs <= nowMs,
    date: new Date(expiresAtMs).toLocaleDateString(locale, {
      year: "numeric",
      month: "short",
      day: "numeric",
    }),
  };
}
