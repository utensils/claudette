import { SpecError } from "../fields";
import type { BlockHost, ChooseRequest, CodeExcerpt, CodeExcerptRequest, HostTextFile } from "../host";
import type { DocumentBlockResources } from "./documentResources";

export interface DocumentHostOptions {
  t: BlockHost["t"];
  /** Resolves once the document has parsed, to its injected resources or
   *  null when it has none. */
  resources: () => Promise<DocumentBlockResources | null>;
  now?: () => Date;
  /** Choose: hand the pick to the bridge. Absent (an exported copy with no
   *  app around it): choice blocks draw without Choose buttons. */
  choose?: (request: ChooseRequest) => void;
}

const own = <T>(record: Record<string, T>, key: string): T | undefined =>
  Object.prototype.hasOwnProperty.call(record, key) ? record[key] : undefined;

/**
 * The `BlockHost` inside a document frame. Strings come bundled, the date
 * from the frame's clock, and file-backed data only from the resources the
 * doc scheme injected for this version (never the workspace, never the
 * network). Anything missing draws "not available in this document" (a
 * `SpecError`, shown as written).
 *
 * Choose posts the pick through the bridge to the app (`documentChoice.ts`)
 * when the document is in a frame. Not offered, so their controls are
 * hidden: open in editor (there is no editor), copy (the sandboxed frame has
 * no clipboard).
 */
export function createDocumentBlockHost({ t, resources, now, choose }: DocumentHostOptions): BlockHost {
  const unavailable = (path: string) => new SpecError(t("rich_block_doc_unavailable", { path }));
  return {
    t,
    now: now ?? (() => new Date()),
    choose,
    readTextFile: async (path): Promise<HostTextFile> => {
      const r = await resources();
      const file = r ? own(r.files, path) : undefined;
      if (!file || typeof file !== "object") throw unavailable(path);
      return { content: file.content ?? null, is_binary: file.is_binary === true, truncated: file.truncated === true };
    },
    readImage: async (path) => {
      const r = await resources();
      const image = r ? own(r.images, path) : undefined;
      if (typeof image !== "string" || !image.startsWith("data:image/")) throw unavailable(path);
      return image;
    },
    readCodeExcerpt: async (request: CodeExcerptRequest): Promise<CodeExcerpt> => {
      const r = await resources();
      const hit = r?.excerpts.find(
        (e) =>
          e.path === request.path &&
          (e.commit ?? undefined) === request.commit &&
          e.from === request.from &&
          e.to === request.to &&
          (e.diff_from ?? undefined) === request.diffFrom,
      );
      if (!hit) throw unavailable(request.path);
      const x = hit.excerpt;
      // No HEAD in a document (D11): an empty head_commit tells the code
      // block not to claim anything about HEAD.
      return {
        commit: x.commit,
        head_commit: "",
        lines: x.lines,
        total_lines: x.total_lines,
        changed_at_head: false,
        exists_at_commit: x.exists_at_commit,
        exists_at_head: true,
        diff: x.diff,
      };
    },
  };
}
