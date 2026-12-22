import { promptRequiredInputsIfDeclared } from "../../hooks/promptRequiredInputs";
import { createReviewWorkspace } from "../../services/tauri/scm";
import { useAppStore } from "../../stores/useAppStore";
import {
  reviewLaunchKey,
  type ReviewLaunchArgs,
} from "../../stores/slices/reviewLaunchSlice";
import type { ReviewWorkspaceResult } from "../../types/plugin";
import { activeReview, reviewProgress } from "../../utils/reviewState";

/** The input modals asked for so far. They share one slot, so they queue. */
let prompts: Promise<unknown> = Promise.resolve();

/** `null` when the user cancels, `undefined` when nothing has to be asked. */
function askInputs(repoId: string) {
  const answer = prompts.then(async () => {
    const prompt = await promptRequiredInputsIfDeclared(repoId);
    if (prompt.modalStillOpen) {
      const store = useAppStore.getState();
      if (store.activeModal === "requiredInputs") store.closeModal();
    }
    return prompt.values;
  });
  prompts = answer.catch(() => {});
  return answer;
}

/** A new review workspace needs the repository's required inputs; a second
 *  review in an existing one does not. */
function needsInputs({ repoId, number, inputValues }: ReviewLaunchArgs): boolean {
  const { repositories, workspaceScmLinks, workspaces } = useAppStore.getState();
  const declared = repositories.find((r) => r.id === repoId)?.required_inputs;
  return (
    !inputValues &&
    !!declared?.length &&
    !activeReview(workspaceScmLinks, workspaces, repoId, number)
  );
}

/** The backend leaves a busy workspace alone. That is only worth saying when
 *  what keeps it busy is not this review. */
function refusedAsBusy(result: ReviewWorkspaceResult): boolean {
  if (result.outcome !== "already_running") return false;
  const stored = useAppStore.getState().workspaceScmLinks[result.link.workspace_id];
  return ![stored, result.link].some((link) => {
    const progress = link && reviewProgress(link);
    return progress === "running" || progress === "waiting";
  });
}

/** Start a review without leaving the page: nothing here selects a workspace.
 *  Does nothing while a start for the same pull request is under way. */
export async function startReview(request: ReviewLaunchArgs): Promise<void> {
  const key = reviewLaunchKey(request.repoId, request.number);
  if (!useAppStore.getState().beginReviewLaunch(key)) return;
  // Kept with a failure, so trying again asks for nothing twice.
  let args = request;
  try {
    if (needsInputs(args)) {
      const inputValues = await askInputs(args.repoId);
      if (inputValues === null) {
        useAppStore.getState().endReviewLaunch(key);
        return;
      }
      args = { ...args, inputValues };
    }
    const result = await createReviewWorkspace(args);
    const state = useAppStore.getState();
    // In the store before the pending state ends, so the row never falls
    // back to "not reviewed" while the backend's events are on their way.
    // A row or link an event already delivered is newer than this answer.
    if (!state.workspaces.some((w) => w.id === result.workspace.id)) {
      state.addWorkspace({ ...result.workspace, remote_connection_id: null });
    }
    if (!state.workspaceScmLinks[result.link.workspace_id]) {
      state.setWorkspaceScmLink(result.link);
    }
    if (result.setup_skipped) state.markReviewSetupSkipped(result.workspace.id);
    if (refusedAsBusy(result)) {
      useAppStore.getState().failReviewLaunch(key, { kind: "busy" }, args);
      return;
    }
    state.endReviewLaunch(key);
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    useAppStore.getState().failReviewLaunch(key, { kind: "error", message }, args);
  }
}
