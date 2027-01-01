import { useEffect, useState } from "react";
import { listBots } from "../../services/tauri/bots";
import { listChatSessions } from "../../services/tauri/chatSessions";
import { listWorkflowRuns } from "../../services/tauri/workflowRuns";
import { useAppStore } from "../../stores/useAppStore";
import type { ChatSession, Workspace } from "../../types";
import type { BotList } from "../../types/bots";
import { factoryErrorMessage } from "../../utils/factoryError";
import { isBotSession } from "../chat/bots/botRunModel";
import { runnableBots } from "../chat/bots/useBotMentionPicker";

export function canAssign(workspace: Workspace) {
  return workspace.status === "Active" && !workspace.remote_connection_id && !!workspace.worktree_path;
}

// The picker returns definitions. Keep the granted level alongside each one,
// since a repository bot can have less access than its definition requests.
function eligibleBots(list: BotList) {
  const eligible = new Set(runnableBots(list));
  return list.bots.flatMap(({ bot, access, source, unavailable }) =>
    bot && eligible.has(bot) && access && !unavailable ? [{ bot, access, source }] : [],
  );
}

interface Targets {
  key: string;
  chats: ChatSession[];
  bots: ReturnType<typeof eligibleBots>;
  error: string | null;
}

/** Session tabs may never have been opened for this workspace. Read the live
 *  targets without replacing a loaded list or changing an active selection. */
export function useTaskTargets(workspace: Workspace | undefined) {
  const [attempt, setAttempt] = useState(0);
  const [loaded, setLoaded] = useState<Targets | null>(null);
  const id = workspace?.id;
  const repo = workspace?.repository_id;
  const key = JSON.stringify([id, repo, workspace?.code_trust, attempt]);

  useEffect(() => {
    if (!id || !repo) return;
    let cancelled = false;
    void Promise.all([listBots(repo, id), listChatSessions(id), listWorkflowRuns(id)])
      .then(([list, sessions, runs]) => {
        if (cancelled) return;
        const active = sessions.filter((s) => s.status === "Active" && s.workspace_id === id);
        // A subsequent chat-session-created event marks this workspace loaded.
        // Seed its other tabs first, so that event cannot hide them.
        const state = useAppStore.getState();
        if (!state.sessionsLoadedByWorkspace[id] && state.workspaces.some((w) => w.id === id && canAssign(w))) {
          state.setSessionsForWorkspace(id, active);
        }
        const chats = active.filter((s) => !isBotSession(runs, s.id));
        setLoaded({ key, bots: eligibleBots(list), chats, error: null });
      })
      .catch((error: unknown) => {
        if (!cancelled) setLoaded({ key, bots: [], chats: [], error: factoryErrorMessage(error) });
      });
    return () => { cancelled = true; };
  }, [id, repo, key]);

  return {
    targets: loaded?.key === key ? loaded : null,
    retry: () => setAttempt((n) => n + 1),
    addChat: (chat: ChatSession) => setLoaded((old) =>
      old?.key === key ? { ...old, chats: [...old.chats, chat] } : old,
    ),
  };
}
