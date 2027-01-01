import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useShallow } from "zustand/react/shallow";
import { listChatSessions } from "../../services/tauri/chatSessions";
import { onWorkflowRunUpdated } from "../../services/tauri/workflowRuns";
import { useAppStore } from "../../stores/useAppStore";
import { loadWorkflowRuns, refreshWorkflowRun } from "../chat/bots/workflowRunsLoader";
import { botTasks, isBotWorkspace } from "./botHomeModel";

const MAX_READS = 4;

/** One subscription for the whole overview. The chat loader orders concurrent
 *  lists, event reads and action responses before applying them to Zustand. */
function watchBotRuns(
  ids: string[],
  setLoading: (loading: boolean) => void,
  reportAttentionErrors: (ids: string[]) => void,
) {
  const active = new Set(ids);
  const queued = new Map<string, () => Promise<void>>();
  let disposed = false;
  let busy = 0;
  let listing = 0;
  let poll: ReturnType<typeof setInterval> | undefined;

  // A workspace list reads every saved report. Bound that work even with
  // many projects, and coalesce repeated updates while the queue is full.
  function drain() {
    while (!disposed && busy < MAX_READS) {
      const entry = queued.entries().next().value;
      if (!entry) return;
      const [key, read] = entry;
      queued.delete(key);
      busy++;
      void read().finally(() => {
        busy--;
        drain();
      });
    }
  }

  // Session tabs normally load this list on first selection. Until then a
  // running bot could be waiting on a question invisible to the overview.
  const preloading = new Set<string>();
  const attentionErrors = new Set<string>();
  async function loadAttention(id: string) {
    const state = useAppStore.getState();
    if (disposed || preloading.has(id) || state.sessionsLoadedByWorkspace[id]) return;
    if (!state.workspaces.some((w) => w.id === id && isBotWorkspace(w))) return;
    if (!state.workflowRuns[id]?.some((r) => !r.ended_at && r.agents.some((a) => a.chat_session_id))) return;
    preloading.add(id);
    try {
      const sessions = await listChatSessions(id);
      if (!disposed && attentionErrors.delete(id)) reportAttentionErrors([...attentionErrors]);
      const next = useAppStore.getState();
      if (!disposed && !next.sessionsLoadedByWorkspace[id] &&
          next.workspaces.some((w) => w.id === id && isBotWorkspace(w))) {
        next.setSessionsForWorkspace(id, sessions);
      }
    } catch (error) {
      if (!disposed) {
        attentionErrors.add(id);
        reportAttentionErrors([...attentionErrors]);
        console.warn("Could not read bot session attention:", error);
      }
    } finally {
      preloading.delete(id);
    }
  }

  function refresh() {
    if (disposed || listing > 0) return;
    listing = active.size;
    setLoading(listing > 0);
    for (const id of active) {
      queued.set("workspace:" + id, async () => {
        await loadWorkflowRuns(id);
        await loadAttention(id);
        if (--listing === 0 && !disposed) setLoading(false);
      });
    }
    drain();
  }

  // Listen first so a change can't fall between the initial read and registration.
  const listener = onWorkflowRunUpdated(({ workspace_id, run_id }) => {
    if (disposed || (workspace_id !== null && !active.has(workspace_id))) return;
    queued.set("run:" + run_id, async () => {
      await refreshWorkflowRun(run_id);
      if (workspace_id !== null) await loadAttention(workspace_id);
    });
    drain();
  }).catch((error: unknown) => {
    if (!disposed) {
      console.warn("Could not listen for bot runs:", error);
      poll = setInterval(refresh, 30_000);
    }
  });
  void listener.then(refresh);
  return {
    refresh,
    stop() {
      disposed = true;
      clearInterval(poll);
      void listener.then((unlisten) => unlisten?.());
    },
  };
}

export function useBotHomeData() {
  const snapshot = useAppStore(
    useShallow((s) => ({
      workspaces: s.workspaces,
      workflowRuns: s.workflowRuns,
      sessionsByWorkspace: s.sessionsByWorkspace,
      agentQuestions: s.agentQuestions,
      planApprovals: s.planApprovals,
      agentApprovals: s.agentApprovals,
    })),
  );
  // Workspace names, agent activity and sidebar order change frequently.
  // Only a change in membership should reload the lists.
  const ids = useAppStore(
    useShallow((s) => s.workspaces.filter(isBotWorkspace).map((w) => w.id).sort()),
  );
  const [attentionErrors, setAttentionErrors] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const watch = useRef<ReturnType<typeof watchBotRuns> | null>(null);
  const refresh = useCallback(() => watch.current?.refresh(), []);
  useEffect(() => {
    setAttentionErrors([]);
    setLoading(ids.length > 0);
    if (!ids.length) return;
    const subscription = watchBotRuns(ids, setLoading, setAttentionErrors);
    watch.current = subscription;
    return () => {
      watch.current = null;
      subscription.stop();
    };
  }, [ids]);

  const failedWorkspaceIds = useAppStore(useShallow((s) => ids.filter((id) =>
    s.workflowRunsFailed[id] || (attentionErrors.includes(id) && !s.sessionsLoadedByWorkspace[id]
      && s.workflowRuns[id]?.some((run) => !run.ended_at)),
  )));
  const tasks = useMemo(() => botTasks(snapshot), [snapshot]);
  return { tasks, loading, failedWorkspaceIds, refresh };
}
