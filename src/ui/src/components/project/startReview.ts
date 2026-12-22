import { createReviewWorkspace } from "../../services/tauri/scm";
import { useAppStore } from "../../stores/useAppStore";
import {
  reviewLaunchKey,
  type ReviewLaunchArgs,
} from "../../stores/slices/reviewLaunchSlice";

/** Start a review without leaving the page: nothing here selects a workspace.
 *  Does nothing while a start for the same pull request is under way. */
export async function startReview(args: ReviewLaunchArgs): Promise<void> {
  const key = reviewLaunchKey(args.repoId, args.number);
  if (!useAppStore.getState().beginReviewLaunch(key)) return;
  try {
    const result = await createReviewWorkspace(args);
    const state = useAppStore.getState();
    // In the store before the pending state ends, so the row never falls
    // back to "not reviewed" while the backend's events are on their way.
    state.addWorkspace({ ...result.workspace, remote_connection_id: null });
    // An event may already have delivered a newer link than this answer.
    if (!state.workspaceScmLinks[result.link.workspace_id]) {
      state.setWorkspaceScmLink(result.link);
    }
    if (result.setup_skipped) state.markReviewSetupSkipped(result.workspace.id);
    state.endReviewLaunch(key);
  } catch (e) {
    useAppStore
      .getState()
      .failReviewLaunch(key, e instanceof Error ? e.message : String(e), args);
  }
}
