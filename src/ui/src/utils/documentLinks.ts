import type { FilePathMatch } from "./filePathLinks";

export const DOCUMENT_SCHEME = "claudette-doc";

// Match the local URLs returned by the document tools (documents/protocol.rs).
// The block kit and received documents live in separate namespaces.
const DOCUMENT_URL = /^claudette-doc:\/\/([0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})\/v([1-9]\d{0,9})$/;

export function parseDocumentLink(href: string) {
  const match = DOCUMENT_URL.exec(href);
  if (!match || Number(match[2]) > 0xffffffff) return null;
  return { documentId: match[1], version: Number(match[2]) };
}

/** Match whole addresses in prose without accepting a prefix of a longer URL. */
export function withDocumentLinks<T extends FilePathMatch>(text: string, files: T[]) {
  if (!text.includes("claudette-doc://")) return files;
  const links = [];
  for (const match of text.matchAll(/(?:^|[\s([<"'])(claudette-doc:\/\/[^\s<>"']+)/g)) {
    const href = match[1].replace(/[.,;:!)\]]+$/, "");
    const target = parseDocumentLink(href);
    if (!target) continue;
    const start = match.index + match[0].length - match[1].length;
    if (files.some((file) => file.start <= start && start < file.end)) continue;
    links.push({ start, end: start + href.length, href, ...target });
  }
  return [...files, ...links].sort((a, b) => a.start - b.start);
}
