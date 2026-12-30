import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  leaveLocalPresence,
  leaveRemotePresence,
  reportLocalPresence,
  reportRemotePresence,
  type PresenceReport,
} from "../services/tauri";
import { useAppStore } from "../stores/useAppStore";
import {
  PRESENCE_REPORT_INTERVAL_MS,
  PRESENCE_TYPING_THROTTLE_MS,
  type WorkspacePresence,
} from "../types/presence";

/** How long after the last keystroke this window stops saying "typing". */
const TYPING_IDLE_MS = 4_000;

/** Keep the store's workspace presence current from `workspace-presence`
 *  events, local and forwarded from remote machines. */
export function usePresenceEvents() {
  useEffect(() => {
    let active = true;
    const unlisten = listen<WorkspacePresence>("workspace-presence", (event) => {
      if (!active) return;
      const { workspace_id, participants, remote_connection_id } = event.payload;
      const store = useAppStore.getState();
      // A host that sends presence also records message authors.
      if (remote_connection_id) store.markAttributingConnection(remote_connection_id);
      store.receiveWorkspacePresence(workspace_id, participants);
    });
    return () => {
      active = false;
      void unlisten.then((fn) => fn());
    };
  }, []);
}

/** Whether a DOM event came from the chat composer. */
function fromComposer(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest("[data-chat-input]") !== null;
}

/** Whether a DOM event came from a terminal. */
function fromTerminal(target: EventTarget | null): boolean {
  return target instanceof Element && target.closest(".xterm") !== null;
}

/** Report this window's presence in `workspaceId` while it is shown: every
 *  few seconds, on a chat switch, when typing starts in the composer, and
 *  when a terminal gains or loses focus. Leaves when the workspace is no
 *  longer shown. Presence is best-effort: errors (an older host that does
 *  not know presence, a dropped connection) are ignored. `enabled` false
 *  (nothing is shared and the workspace is local) reports nothing and
 *  sets up no timers or listeners. */
export function useReportPresence(
  workspaceId: string | null,
  remoteConnectionId: string | null,
  chatSessionId: string | null,
  enabled = true,
) {
  const typingUntil = useRef(0);
  const lastTypingReport = useRef(0);
  const inTerminal = useRef(false);
  const chat = useRef(chatSessionId);
  const reportNow = useRef<() => void>(() => {});

  // A chat switch is reported at once, without leaving the workspace.
  // Declared before the workspace effect so that, when both change in one
  // render, the chat is current before the new workspace's first report
  // (the old workspace's cleanup has already made `reportNow` a no-op).
  useEffect(() => {
    if (chat.current === chatSessionId) return;
    chat.current = chatSessionId;
    reportNow.current();
  }, [chatSessionId]);

  useEffect(() => {
    if (!workspaceId || !enabled) return;
    let stopped = false;
    // Nothing from the previous workspace carries over: not its chat, and
    // not typing or a focused terminal.
    chat.current = chatSessionId;
    typingUntil.current = 0;
    lastTypingReport.current = 0;
    inTerminal.current = false;

    const report = () => {
      if (stopped || document.hidden) return;
      const r: PresenceReport = {
        workspaceId,
        chatSessionId: chat.current,
        typing: Date.now() < typingUntil.current,
        inTerminal: inTerminal.current,
      };
      const store = useAppStore.getState();
      if (remoteConnectionId) {
        reportRemotePresence(remoteConnectionId, r)
          .then((reply) => {
            if (stopped || !reply?.presence) return;
            // A host that serves presence also records message authors.
            store.markAttributingConnection(remoteConnectionId);
            store.setPresenceSelfKey(remoteConnectionId, reply.you);
            store.setWorkspacePresence(workspaceId, reply.presence.participants);
          })
          .catch(() => {});
      } else {
        reportLocalPresence(r)
          .then((presence) => {
            if (!stopped) store.setWorkspacePresence(workspaceId, presence.participants);
          })
          .catch(() => {});
      }
    };
    reportNow.current = report;

    const onInput = (e: Event) => {
      if (!fromComposer(e.target)) return;
      const now = Date.now();
      typingUntil.current = now + TYPING_IDLE_MS;
      if (now - lastTypingReport.current >= PRESENCE_TYPING_THROTTLE_MS) {
        lastTypingReport.current = now;
        report();
      }
    };
    const onFocusIn = (e: FocusEvent) => {
      if (fromTerminal(e.target) && !inTerminal.current) {
        inTerminal.current = true;
        report();
      }
    };
    const onFocusOut = (e: FocusEvent) => {
      if (fromTerminal(e.target) && !fromTerminal(e.relatedTarget) && inTerminal.current) {
        inTerminal.current = false;
        report();
      }
    };
    const onVisibility = () => {
      if (!document.hidden) report();
    };

    report();
    const interval = window.setInterval(report, PRESENCE_REPORT_INTERVAL_MS);
    document.addEventListener("input", onInput, true);
    document.addEventListener("focusin", onFocusIn, true);
    document.addEventListener("focusout", onFocusOut, true);
    document.addEventListener("visibilitychange", onVisibility);

    return () => {
      stopped = true;
      reportNow.current = () => {};
      window.clearInterval(interval);
      document.removeEventListener("input", onInput, true);
      document.removeEventListener("focusin", onFocusIn, true);
      document.removeEventListener("focusout", onFocusOut, true);
      document.removeEventListener("visibilitychange", onVisibility);
      if (remoteConnectionId) {
        leaveRemotePresence(remoteConnectionId).catch(() => {});
        // Re-read when shown again; a closed connection sends no more events.
        useAppStore.getState().setWorkspacePresence(workspaceId, []);
      } else {
        leaveLocalPresence().catch(() => {});
      }
    };
    // `chatSessionId` is read once, at the start; later switches go
    // through the effect above.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [workspaceId, remoteConnectionId, enabled]);
}
