import { invoke } from "@tauri-apps/api/core";
import type { Bot, BotList, BotPermission, ListedBot, SavedBot } from "../../types/bots";

// Bots live on this machine and only its owner approves them, so none of
// these are routed to a paired server. All reject with `{ code, message }`.

/**
 * The bots in effect for a repository, or only the app's and built-in ones
 * without one. With a workspace, the list also says whether that is trusted.
 */
export function listBots(
  repositoryId: string | null,
  workspaceId: string | null = null,
): Promise<BotList> {
  return invoke("list_bots", { repositoryId, workspaceId });
}

export function getBot(handle: string, repositoryId: string | null): Promise<ListedBot> {
  return invoke("get_bot", { handle, repositoryId });
}

export function createBot(bot: Bot): Promise<SavedBot> {
  return invoke("create_bot", { bot });
}

/** Replace the app bot named `handle`; `bot` may carry a new handle. */
export function updateBot(handle: string, bot: Bot): Promise<SavedBot> {
  return invoke("update_bot", { handle, bot });
}

export function deleteBot(handle: string): Promise<void> {
  return invoke("delete_bot", { handle });
}

/** `fingerprint` is the listed one: the bot is refused if it changed since. */
export function approveRepositoryBot(
  repositoryId: string,
  handle: string,
  fingerprint: string,
  access: BotPermission,
): Promise<void> {
  return invoke("approve_repository_bot", { repositoryId, handle, fingerprint, access });
}

export function revokeRepositoryBotApproval(repositoryId: string, handle: string): Promise<void> {
  return invoke("revoke_repository_bot_approval", { repositoryId, handle });
}
