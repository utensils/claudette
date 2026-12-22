// Sharing documents through the relay, documents received that way, and
// public pages and private links (issues 1282, 1283 and 1284). Mirrors
// `src/relay/share/sending.rs`, `src/relay/share/records.rs`,
// `src/documents/received.rs` and `src/relay/pages/outgoing.rs` (snake_case,
// as serde writes them).
//
// Page addresses are secrets (D83): a private link's `link` is shown once
// and kept only in the dialog that made it; a public page's `url` is never
// logged or put in the store.

import type { DocumentWarning } from "./documents";

/** Who a share is for (`ShareTarget`). */
export type RelayShareTarget =
  | { kind: "own_devices" }
  | { kind: "person"; account_id: string }
  | { kind: "team"; team_id: string };

export type RelayShareTargetKind = RelayShareTarget["kind"];

/** Why a share did not reach an account or one of its devices. */
export type RelayMissedReason =
  | "not_pinned"
  | "not_verified"
  | "refused"
  | "quarantined"
  | "log_unavailable"
  | "log_refused"
  | "no_desktops"
  | "not_reachable"
  | "mailbox_full"
  | "not_sent"
  /** The relay gave no clear answer: it may have been sent. */
  | "unconfirmed";

export interface RelayRecipientView {
  account_id: string;
  device_id: string;
  device_name: string;
  own_account: boolean;
}

export interface RelayMissedRecipient {
  account_id: string;
  device_id: string | null;
  device_name: string | null;
  /** One of `RelayMissedReason`; a newer core may send another. */
  reason: string;
}

/** What a share did. `send_id` is null when it reached nobody. */
export interface RelayShared {
  send_id: string | null;
  share: string | null;
  version: number;
  sent_to: RelayRecipientView[];
  missed: RelayMissedRecipient[];
  tags_truncated: boolean;
  /** Milliseconds since the epoch. */
  expires_at: number;
}

export interface RelayWithdrawn {
  items_withdrawn: number;
  pending_deliveries: number;
}

/** One send, as `relay_doc_shares` lists it. */
export interface RelaySendView {
  send_id: string;
  share: string;
  document_id: string;
  version: number;
  target: RelayShareTarget;
  recipients: number;
  created_at: number;
  expires_at: number;
  /** `posted`, `unconfirmed` (may be stored on the relay: withdraw to be
   *  sure), `withdrawn` or `failed`. */
  state: string;
  /** Devices that have not fetched it yet; null when unknown. */
  pending_devices: number | null;
}

export interface RelaySharesList {
  available: boolean;
  synced: boolean;
  sends: RelaySendView[];
}

/** `sender_trust` (`src/documents/received.rs`):
 *  - `own`: this account, under its current root;
 *  - `compared`, `link`, `first_use`: the sender's pin's trust now;
 *  - `superseded`: signed by a key the sender no longer uses;
 *  - `refused`: the account is refused now;
 *  - `unpinned`: this device no longer pins the account. */
export type RelaySenderTrust =
  | "own"
  | "compared"
  | "link"
  | "first_use"
  | "superseded"
  | "refused"
  | "unpinned";

/** A document received through the relay. Its id is local and never a
 *  document id of the user's own library. */
export interface RelayReceivedDocument {
  id: string;
  title: string;
  description: string;
  tags: string[];
  latest_version: number;
  sender_account_id: string;
  /** The name this device knows the sender by, if any: self-chosen. */
  sender_name: string | null;
  from_own_account: boolean;
  /** How far this device trusts the identity that sent the latest
   *  version, worked out by the core now. Shown as given. */
  sender_trust: RelaySenderTrust;
  relay_origin: string;
  /** A version arrived twice with different content. */
  conflicting: boolean;
  /** When the latest version expired or expires on the relay (ms). */
  expires_at: number;
  received_at: string;
  updated_at: string;
}

export interface RelayReceivedVersion {
  version: number;
  title: string;
  description: string;
  tags: string[];
  byte_size: number;
  hosts: string[];
  warnings: DocumentWarning[];
  sender_device_id: string;
  sent_at: number;
  expires_at: number;
  received_at: string;
  url: string;
}

export interface RelayReceivedDocumentDetail {
  document: RelayReceivedDocument;
  /** Newest first. */
  versions: RelayReceivedVersion[];
}

/** Payload of the `document-received` event. */
export interface RelayDocumentReceived {
  id: string;
  version: number;
  new: boolean;
  /** The version arrived again with different content. */
  conflicting?: boolean;
}

// ---- Pages ----

export type RelayPageMode = "public" | "private_link";
export type RelayPageState = "live" | "taken_down" | "pending";

export interface RelayOutgoingPage {
  /** The local handle for update and remove. */
  id: string;
  mode: RelayPageMode;
  document_id: string;
  document_title: string | null;
  document_version: number;
  revision: number;
  /** Milliseconds since the epoch. */
  expires_at: number;
  state: RelayPageState;
  /** A public page's address (a secret); null for a private link. */
  url: string | null;
}

export interface RelayPagesList {
  available: boolean;
  synced: boolean;
  pages: RelayOutgoingPage[];
}

/** A new page and its address, shown once. */
export interface RelayPublished {
  page: RelayOutgoingPage;
  link: string;
}

export interface RelayRepublished {
  page: RelayOutgoingPage;
  /** A new private link, shown once; null when updated in place. */
  link: string | null;
  /** The old page a new private link replaces; it stays live until removed. */
  replaces: string | null;
}
