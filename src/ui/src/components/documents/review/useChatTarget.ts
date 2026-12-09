import { useEffect, useState } from "react";
import { useAppStore } from "../../../stores/useAppStore";
import { getChatSession } from "../../../services/tauri/chatSessions";
import type { DocumentVersion } from "../../../types/documents";
import {
  chatTarget,
  isSessionMissingError,
  type ChatTarget,
  type SessionProbe,
} from "./reviewModel";

/**
 * Whether the chat a version was made in can still be opened. The workspace
 * comes from the store; the session is asked for, since the store only holds
 * the sessions of workspaces it has opened. Ids come from the version's own
 * provenance, never from the document's first version.
 */
export function useChatTarget(version: DocumentVersion | undefined): ChatTarget {
  const workspaces = useAppStore((s) => s.workspaces);
  const sessionId = version?.author.chat_session_id ?? null;
  const [probed, setProbed] = useState<{ sessionId: string; probe: SessionProbe } | null>(null);

  useEffect(() => {
    if (!sessionId) return;
    let stale = false;
    getChatSession(sessionId)
      .then((session) => {
        if (!stale) {
          setProbed({
            sessionId,
            probe: { kind: "found", status: session.status === "Archived" ? "Archived" : "Active" },
          });
        }
      })
      .catch((err: unknown) => {
        if (!stale) {
          setProbed({
            sessionId,
            probe: isSessionMissingError(err) ? { kind: "missing" } : { kind: "failed" },
          });
        }
      });
    return () => {
      stale = true;
    };
  }, [sessionId]);

  if (!version) return { kind: "unavailable", reason: "none" };
  const probe: SessionProbe =
    probed !== null && probed.sessionId === sessionId ? probed.probe : { kind: "unknown" };
  return chatTarget(version, version.author, workspaces, probe);
}
