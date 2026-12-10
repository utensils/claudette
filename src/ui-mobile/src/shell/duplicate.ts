/**
 * True when a send failed only because the host already stored a message under the same id: a retry after a
 * reply was lost. The host persists the client's `message_id` as the row key, so the repeat is refused on the
 * key and the first attempt is the one that counts. Matched on the host's text, which is not a stable contract.
 */
export function alreadyStored(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error);
  return /UNIQUE constraint|PRIMARY KEY|already exists/i.test(text);
}
