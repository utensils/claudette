import { invoke } from "@tauri-apps/api/core";
import type {
  RelayPagesList,
  RelayPageMode,
  RelayPublished,
  RelayReceivedDocument,
  RelayReceivedDocumentDetail,
  RelayRepublished,
  RelayShared,
  RelaySharesList,
  RelayShareTargetKind,
  RelayWithdrawn,
} from "../../types/relayDocuments";

// Sharing documents, documents received, public pages and private links
// (issues 1282 to 1284). Every command is local-only on the Rust side (D79)
// and rejects with a `RelayUiError` ({code, message}).
// Replies can hold a page address or a private link, both secrets (D83):
// these wrappers never log or keep them.

/** Rust's `document-received` event (`relay_ui::DOCUMENT_RECEIVED_EVENT`). */
export const DOCUMENT_RECEIVED_EVENT = "document-received";

/** Share `version` of a document with `targetKind` (`targetId`: the account
 *  or team). `expiresInSeconds` defaults to 7 days on the Rust side. */
export function relayShareDocument(
  documentId: string,
  version: number | null,
  targetKind: RelayShareTargetKind,
  targetId: string | null,
  expiresInSeconds: number | null,
): Promise<RelayShared> {
  return invoke("relay_doc_share", {
    documentId,
    version,
    targetKind,
    targetId,
    expiresInSeconds,
  });
}

/** Withdraw a send. Copies already fetched cannot be recalled. */
export function relayWithdrawShare(sendId: string): Promise<RelayWithdrawn> {
  return invoke("relay_doc_withdraw", { sendId });
}

export function relayListShares(): Promise<RelaySharesList> {
  return invoke("relay_doc_shares");
}

/** Documents received through the relay, newest first. Works with the relay off. */
export function relayListReceivedDocs(): Promise<RelayReceivedDocument[]> {
  return invoke("relay_received_docs");
}

export function relayGetReceivedDoc(id: string): Promise<RelayReceivedDocumentDetail> {
  return invoke("relay_received_doc_get", { id });
}

export function relayDeleteReceivedDoc(id: string): Promise<boolean> {
  return invoke("relay_received_doc_delete", { id });
}

/** Make a public page or a private link of `version`. A public page needs
 *  `relayReadableConfirmed`: the person confirmed the relay operator can
 *  read it. The reply's `link` is the only copy of the address. */
export function relayCreatePage(
  documentId: string,
  version: number | null,
  mode: RelayPageMode,
  relayReadableConfirmed: boolean,
  expiresInSeconds: number | null,
): Promise<RelayPublished> {
  return invoke("relay_page_publish", {
    documentId,
    version,
    mode,
    relayReadableConfirmed,
    expiresInSeconds,
  });
}

/** Put a newer version on page `id`. For a private link, `pastedLink` (the
 *  old link pasted back) updates it in place; without it a new link is made. */
export function relayUpdatePage(
  id: string,
  version: number | null,
  pastedLink: string | null,
  relayReadableConfirmed: boolean,
  expiresInSeconds: number | null,
): Promise<RelayRepublished> {
  return invoke("relay_page_republish", {
    id,
    version,
    pastedLink,
    relayReadableConfirmed,
    expiresInSeconds,
  });
}

export function relayRemovePage(id: string): Promise<void> {
  return invoke("relay_page_unpublish", { id });
}

/** This account's pages. Waits behind any page upload in flight. */
export function relayListPages(): Promise<RelayPagesList> {
  return invoke("relay_pages");
}
