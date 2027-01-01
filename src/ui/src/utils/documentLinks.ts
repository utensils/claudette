import { findDocumentLinks } from "../components/documents/documentFrameMessages";
import type { FilePathMatch } from "./filePathLinks";

/** Merge document references with the file matches already resolved by this surface. */
export function withDocumentLinks<T extends FilePathMatch>(text: string, files: T[]) {
  const links = findDocumentLinks(text);
  if (links.length === 0) return files;
  const separate = links.filter(({ start }) =>
    !files.some((file) => file.start <= start && start < file.end),
  );
  return [...files, ...separate].sort((a, b) => a.start - b.start);
}
