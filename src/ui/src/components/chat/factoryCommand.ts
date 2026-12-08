import i18n from "../../i18n";
import { clearFactoryProposalRefusal } from "../../services/tauri";
import { useAppStore } from "../../stores/useAppStore";
import { openFactoryBoard } from "../factory/openFactory";

export const FACTORY_COMMAND_NAME = "factory";

export type ParsedFactoryArgs = { kind: "setup"; goal: string } | { kind: "status" };

/** `/factory status` lists this project's factories; anything else is the goal (possibly empty). */
export function parseFactoryArgs(args: string): ParsedFactoryArgs {
  const goal = args.trim();
  return goal.toLowerCase() === "status" ? { kind: "status" } : { kind: "setup", goal };
}

export interface FactoryCommandDeps {
  sessionId: string | null;
  workspaceId: string | null;
  addLocalMessage: (text: string) => void;
}

/**
 * `/factory [goal | status]`. Opens the setup sheet with the goal, this chat's
 * project and the chat as context; never sends a prompt and never starts
 * anything (a person finishes the sheet). Invoking it lets the agent propose
 * again in this chat after "Keep working here".
 */
export async function executeFactoryCommand(args: string, deps: FactoryCommandDeps): Promise<void> {
  const state = useAppStore.getState();
  const ws = deps.workspaceId ? state.workspaces.find((w) => w.id === deps.workspaceId) : undefined;
  const repo = ws ? state.repositories.find((r) => r.id === ws.repository_id) : undefined;
  if (!ws) {
    deps.addLocalMessage(i18n.t("factoryStart:command.no_workspace"));
    return;
  }
  if (ws.remote_connection_id || !repo || repo.remote_connection_id) {
    deps.addLocalMessage(i18n.t("factoryStart:command.remote"));
    return;
  }
  const parsed = parseFactoryArgs(args);
  if (parsed.kind === "status") {
    const mine = state.factories.filter(
      (f) => f.repository_id === repo.id && f.status !== "archived",
    );
    const target = mine.find((f) => f.status === "active") ?? mine[0];
    if (!target) {
      state.addToast(i18n.t("factoryStart:command.no_factories"));
      return;
    }
    await openFactoryBoard(target);
    return;
  }
  if (deps.sessionId) {
    // Best effort: a failure here must not stop the sheet from opening.
    await clearFactoryProposalRefusal(deps.sessionId).catch(() => 0);
  }
  state.openModal("createFactory", {
    repoId: repo.id,
    goal: parsed.goal,
    ...(deps.sessionId ? { sourceChatSessionId: deps.sessionId } : {}),
  });
}
