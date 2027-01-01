import type { AppState } from "./useAppStore";

/** Top-level pages share the center and retain the workspace to return to. */
export const closedCenterPages = {
  schedulerOpen: false,
  documentsOpen: false,
  workflowsOpen: false,
  botHomeOpen: false,
  claudetteChatOpen: false,
} as const;

export type CenterViewState = Pick<
  AppState,
  "selectedWorkspaceId" | "selectedRepositoryId" | keyof typeof closedCenterPages
>;

export function isCenterPageOpen(s: CenterViewState): boolean {
  return s.schedulerOpen || s.documentsOpen || s.workflowsOpen || s.botHomeOpen || s.claudetteChatOpen;
}

/** Used by both goToDashboard and the sidebar's Dashboard row. */
export function isOnGlobalDashboard(s: CenterViewState): boolean {
  return s.selectedWorkspaceId === null && s.selectedRepositoryId === null && !isCenterPageOpen(s);
}
