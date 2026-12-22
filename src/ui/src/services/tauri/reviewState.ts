import { invoke } from "@tauri-apps/api/core";
import type { PullRequest } from "../../types/plugin";
import type { ReviewChange } from "../../types/reviewState";

/** The review workspaces, archived ones included, whose pull request gained
 *  commits since the review, with how many. One call for the whole page; it
 *  can take as long as a fetch, so don't hold the list back for it. Pull
 *  requests without a known head are left out, and a paired machine's
 *  repository gives an empty list. */
export function listReviewChanges(
  repoId: string,
  pullRequests: readonly Pick<PullRequest, "number" | "head_sha">[],
): Promise<ReviewChange[]> {
  return invoke("list_review_changes", {
    repoId,
    pullRequests: pullRequests.map(({ number, head_sha }) => ({
      number,
      head_sha: head_sha ?? null,
    })),
  });
}
