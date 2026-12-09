/** What the library needs to put the user back where they were after Back
 *  from the review view. Module state, never persisted: the library unmounts
 *  while a document is open, so the position is kept here. */
interface Scroll {
  documentId: string;
  top: number;
}

let scroll: Scroll | null = null;
let returning: string | null = null;

/** A card was opened: remember how far the list was scrolled. */
export function rememberLibraryScroll(documentId: string, top: number): void {
  scroll = { documentId, top };
}

/** Back from the review of `documentId`: the next library mount restores. */
export function requestLibraryReturn(documentId: string): void {
  returning = documentId;
}

/** Read once by the library on mount. `null` unless it follows a Back. */
export function takeLibraryReturn(): { documentId: string; top: number | null } | null {
  const documentId = returning;
  returning = null;
  if (documentId === null) return null;
  const top = scroll !== null && scroll.documentId === documentId ? scroll.top : null;
  scroll = null;
  return { documentId, top };
}
