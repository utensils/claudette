import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { getWorkspaceTurn, onWorkspaceTurnChanged } from "../../../services/tauri/workflowRuns";
import { useAppStore } from "../../../stores/useAppStore";
import type { AppState } from "../../../stores/useAppStore";
import type { WorkspaceEditor } from "../../../types/workflowRuns";
import { revealHidden } from "../../../utils/revealInvisible";
import { localized } from "../../workflows/page/pageModel";
import { isBotSession } from "./botRunModel";

/** Mirrors `WORKSPACE_BUSY` in `src/workflow/workspace_turn.rs`. */
export function isWorkspaceBusyError(error: unknown): boolean {
  return String(error).includes("workspace_busy:");
}

type TurnState = Pick<AppState, "sessionsByWorkspace" | "workspaceEditors" | "workflowRuns">;

/**
 * The bot that edits files, or the step of a workflow that is at work, in the session's
 * workspace, when messages to the session's agent have to wait for it. The backend decides; this only saves a
 * message from being refused, and says why it waits.
 */
export function editorBlocking(state: TurnState, sessionId: string): WorkspaceEditor | null {
  for (const [workspaceId, sessions] of Object.entries(state.sessionsByWorkspace)) {
    if (!sessions.some((s) => s.id === sessionId)) continue;
    const editor = state.workspaceEditors[workspaceId];
    if (!editor || editor.session_id === sessionId) return null;
    if (!isBotSession(state.workflowRuns[workspaceId], sessionId)) return editor;
    // A bot that cannot edit works beside it.
    const own = state.workflowRuns[workspaceId]
      ?.flatMap((run) => run.agents)
      .find((agent) => agent.chat_session_id === sessionId);
    const access = own?.bot_config?.bot?.permission;
    return access === "standard" || access === "full" ? editor : null;
  }
  return null;
}

export interface TurnNotice {
  text: string;
  /** What has the workspace. */
  kind: WorkspaceEditor["kind"];
}

/** Why a message to the session's agent waits, or null when it need not. */
export function useTurnNotice(sessionId: string | null): TurnNotice | null {
  const { t } = useTranslation("chat");
  const { t: tw } = useTranslation("workflows");
  const editor = useAppStore((s) => (sessionId === null ? null : editorBlocking(s, sessionId)));
  // For a command, `bot` is the step's id: the run has its title.
  const workflow = useAppStore((s) => {
    if (editor?.kind !== "command") return null;
    const runs = Object.values(s.workflowRuns).flat();
    return runs.find((run) => run.id === editor.run_id)?.workflow ?? null;
  });
  if (!editor) return null;
  const { kind } = editor;
  if (editor.left) {
    const text = t("bot_left_notice", { name: editor.bot, process: revealHidden(editor.left) });
    return { kind, text };
  }
  if (kind === "pull_request") return { kind, text: t("pull_request_notice") };
  if (kind !== "command") return { kind, text: t("bot_editing_notice", { name: editor.bot }) };
  const definition = workflow ? localized(tw, workflow.source, workflow.definition) : undefined;
  const step = definition?.steps[editor.bot]?.title;
  const text = step ? t("command_notice_step", { step: revealHidden(step) }) : t("command_notice");
  return { kind, text };
}

const asked: Record<string, number> = {};

/** Read whose turn it is. False when it could not be read. */
export async function loadWorkspaceTurn(workspaceId: string): Promise<boolean> {
  const mine = (asked[workspaceId] = (asked[workspaceId] ?? 0) + 1);
  try {
    const editor = await getWorkspaceTurn(workspaceId);
    // A later read knows better than this one.
    if (asked[workspaceId] === mine) {
      useAppStore.getState().setWorkspaceEditor(workspaceId, editor ?? null);
    }
    return true;
  } catch (err) {
    console.warn("Could not read whose turn it is:", err);
    return false;
  }
}

/** Keeps `workspaceEditors` current for the whole window. Call it once. */
export function useWorkspaceTurns() {
  const selected = useAppStore((s) => s.selectedWorkspaceId);
  const remote = useAppStore((s) =>
    Boolean(s.workspaces.find((w) => w.id === s.selectedWorkspaceId)?.remote_connection_id),
  );
  useEffect(() => {
    const listening = Promise.resolve()
      .then(() => onWorkspaceTurnChanged(({ workspace_id }) => void loadWorkspaceTurn(workspace_id)))
      .catch((err: unknown) => {
        console.warn("Could not listen for turns:", err);
        return () => {};
      });
    return () => void listening.then((stop) => stop());
  }, []);
  // A window that was loaded again missed the event.
  useEffect(() => {
    if (selected && !remote) void loadWorkspaceTurn(selected);
  }, [selected, remote]);
}
