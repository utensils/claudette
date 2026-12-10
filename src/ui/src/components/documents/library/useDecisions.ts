import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { DOCUMENT_CHANGED_EVENT, listDocumentDecisions } from "../../../services/tauri/documents";
import type { DocumentChangedPayload, DocumentDecision } from "../../../types/documents";
import { decisionsFilter, type DecisionsViewFilters } from "./decisionsModel";

export type DecisionsData =
  | { status: "loading" }
  | { status: "error"; message: string }
  | {
      status: "ready";
      decisions: DocumentDecision[];
      /** The last reload failed, so these rows may be out of date. */
      stale: boolean;
    };

/** The decisions index for `filters`, reloaded when they change and on
 *  every `document-changed` event (a create, edit, accept or meta change can
 *  all change a row). A reply that a newer load overtook is dropped. A
 *  failed reload keeps the rows already shown. */
export function useDecisions(filters: DecisionsViewFilters): {
  data: DecisionsData;
  reload: () => Promise<void>;
} {
  const [data, setData] = useState<DecisionsData>({ status: "loading" });
  const seq = useRef(0);
  const { status, repositoryId } = filters;

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    try {
      const decisions = await listDocumentDecisions(decisionsFilter({ status, repositoryId }));
      if (mine !== seq.current) return;
      setData({
        status: "ready",
        decisions: Array.isArray(decisions) ? decisions : [],
        stale: false,
      });
    } catch (err) {
      if (mine !== seq.current) return;
      const message = err instanceof Error ? err.message : String(err);
      // Rows already shown stay, marked as possibly out of date.
      setData((prev) =>
        prev.status === "ready" ? { ...prev, stale: true } : { status: "error", message },
      );
    }
  }, [status, repositoryId]);

  useEffect(() => {
    // New filters show a loading state, not the rows of the old ones.
    setData({ status: "loading" });
    void reload();
  }, [reload]);

  useEffect(() => {
    let disposed = false;
    const listener = listen<DocumentChangedPayload>(DOCUMENT_CHANGED_EVENT, () => {
      if (!disposed) void reload();
    });
    return () => {
      disposed = true;
      void listener.then((unlisten) => unlisten()).catch(() => {});
    };
  }, [reload]);

  return { data, reload };
}
