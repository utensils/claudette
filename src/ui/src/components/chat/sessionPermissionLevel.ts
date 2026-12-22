import type { AppState, PermissionLevel } from "../../stores/useAppStore";

/** The level a session's turns run at, as the backend will decide it. Every
 *  session in a workspace made to review a pull request is held to `review`,
 *  whatever level was picked or saved for it. */
export function sessionPermissionLevel(
  state: Pick<AppState, "permissionLevel" | "workspaceScmLinks">,
  workspaceId: string,
  sessionId: string,
): PermissionLevel {
  if (state.workspaceScmLinks[workspaceId]?.purpose === "review") return "review";
  return state.permissionLevel[sessionId] ?? "full";
}
