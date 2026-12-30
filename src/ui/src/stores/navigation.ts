import type { AppState } from "./useAppStore";

/** The state that decides which page fills the center view. */
export type CenterViewState = Pick<
  AppState,
  | "selectedWorkspaceId"
  | "selectedRepositoryId"
  | "schedulerOpen"
  | "documentsOpen"
  | "claudetteChatOpen"
  | "factoryPortfolioRepoId"
>;

/**
 * True on the global dashboard: no workspace, project page, factory page,
 * Loops and Schedules, Documents, or Claudette Chat is open. `goToDashboard`
 * and the sidebar's Dashboard row both read this, so they can't disagree.
 */
export function isOnGlobalDashboard(s: CenterViewState): boolean {
  return (
    s.selectedWorkspaceId === null &&
    s.selectedRepositoryId === null &&
    !s.schedulerOpen &&
    !s.documentsOpen &&
    !s.claudetteChatOpen &&
    !s.factoryPortfolioRepoId
  );
}
