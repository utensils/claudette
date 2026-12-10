import { useEffect, useState } from "react";
import { diffDocumentVersions } from "../../../services/tauri/documents";
import type { DiffKind, DocumentDiff } from "../../../types/documents";

export type DiffState =
  | { status: "idle" }
  | { status: "loading" }
  | { status: "error"; message: string }
  | {
      status: "ready";
      diff: DocumentDiff;
      /** Set when the visible-text diff is empty: whether the HTML differs.
       *  `null` while that is being asked. */
      htmlChanged: boolean | "failed" | null;
    };

interface Keyed {
  key: string;
  state: DiffState;
}

/**
 * The core's diff from `from` to `to`. Versions never change, so the answer
 * for a key is final. When the visible-text diff comes back empty, the HTML
 * diff is asked for as well, to tell "only markup changed" from "identical".
 * `from === null` or `enabled === false` asks for nothing.
 */
export function useDiff(
  documentId: string,
  from: number | null,
  to: number,
  kind: DiffKind,
  enabled: boolean,
): DiffState {
  const key = `${documentId}:${from}:${to}:${kind}`;
  const [held, setHeld] = useState<Keyed | null>(null);
  const active = enabled && from !== null;

  useEffect(() => {
    if (!active || from === null) return;
    let stale = false;
    diffDocumentVersions(documentId, from, to, kind)
      .then(async (diff) => {
        if (stale) return;
        const empty = diff.stats.added === 0 && diff.stats.removed === 0 && !diff.too_large;
        setHeld({ key, state: { status: "ready", diff, htmlChanged: kind === "text" && empty ? null : false } });
        if (kind !== "text" || !empty) return;
        let htmlChanged: boolean | "failed";
        try {
          const html = await diffDocumentVersions(documentId, from, to, "html");
          htmlChanged = html.stats.added > 0 || html.stats.removed > 0;
        } catch {
          // Not an answer either way: never report it as "the HTML changed".
          htmlChanged = "failed";
        }
        if (!stale) setHeld({ key, state: { status: "ready", diff, htmlChanged } });
      })
      .catch((err: unknown) => {
        if (stale) return;
        setHeld({
          key,
          state: { status: "error", message: err instanceof Error ? err.message : String(err) },
        });
      });
    return () => {
      stale = true;
    };
  }, [active, documentId, from, to, kind, key]);

  if (!active) return { status: "idle" };
  return held !== null && held.key === key ? held.state : { status: "loading" };
}
