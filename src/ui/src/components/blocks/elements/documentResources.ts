/**
 * The per-version data file-backed blocks read in a document (rich blocks
 * D11): resolved at publish, stored with the version, injected by the doc
 * scheme. Filling and injecting it is issue #1220; this module fixes the shape and
 * how the kit finds it.
 *
 * The Rust side is `BlockResources` in `src/documents/block_resources.rs`;
 * both are pinned to `src/tests/fixtures/documents/block-resources.json`.
 *
 * The scheme injects one `<script type="application/json"
 * data-claudette-block-resources>` before `</body>`. The kit reads the last
 * such element after the document has parsed. There is no HEAD data: in a
 * document an excerpt is what was pinned at publish, and "changed at HEAD"
 * is shown only in chat (D11).
 */
import type { ExcerptDiffLine, ExcerptLine, HostTextFile } from "../host";

export const RESOURCES_ATTR = "data-claudette-block-resources";

export interface ResourceExcerpt {
  path: string;
  /** The block's `commit` as written; absent when it pinned none. */
  commit?: string;
  from: number;
  to: number;
  /** The block's `diff.from` as written. */
  diff_from?: string;
  excerpt: {
    /** Full SHA the lines were read at (HEAD at publish when unpinned). */
    commit: string;
    lines: ExcerptLine[];
    total_lines: number;
    exists_at_commit: boolean;
    diff?: { from: string; lines: ExcerptDiffLine[] };
  };
}

export interface DocumentBlockResources {
  /** Text files by workspace-relative path, as the block names them. */
  files: Record<string, HostTextFile>;
  /** Images by workspace-relative path, as `data:` URLs. */
  images: Record<string, string>;
  /** One per distinct `cd-code` request. */
  excerpts: ResourceExcerpt[];
}

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** `value` as resources, or null when it does not have the shape. Entries
 *  are checked when they are used, not here. */
export function asResources(value: unknown): DocumentBlockResources | null {
  if (!isRecord(value)) return null;
  const { files, images, excerpts } = value;
  if (!isRecord(files) || !isRecord(images) || !Array.isArray(excerpts)) return null;
  return value as unknown as DocumentBlockResources;
}

/** The resources injected into `doc`, or null when there are none (or they
 *  do not parse). Call once the document has parsed. */
export function readInjectedResources(doc: Document): DocumentBlockResources | null {
  const all = doc.querySelectorAll(`script[type="application/json"][${RESOURCES_ATTR}]`);
  const last = all[all.length - 1];
  if (!last) return null;
  try {
    return asResources(JSON.parse(last.textContent ?? ""));
  } catch {
    return null;
  }
}
