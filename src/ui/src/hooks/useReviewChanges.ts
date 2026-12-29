import { useEffect, useMemo, useState } from "react";
import { listReviewChanges } from "../services/tauri/reviewState";
import { useAppStore } from "../stores/useAppStore";
import type { PullRequest } from "../types/plugin";
import type { ReviewChange } from "../types/reviewState";

/** What the reviewed pull requests gained since. Asked once per list and again
 *  when a list is refreshed or a review records another commit; never holds
 *  the list back. */
export function useReviewChanges(
  repoId: string,
  pullRequests: readonly PullRequest[],
  refreshedAt: string,
): readonly ReviewChange[] {
  const reviewed = useAppStore((s) =>
    Object.values(s.workspaceScmLinks)
      .filter((l) => l.repo_id === repoId && l.purpose === "review")
      .map((l) => `${l.number}:${l.reviewed_sha ?? ""}`)
      .sort()
      .join(","),
  );
  const listed = useMemo(
    () => [...new Map(pullRequests.map((pr) => [pr.number, pr])).values()],
    [pullRequests],
  );
  const key = `${repoId}|${refreshedAt}|${reviewed}|${listed
    .map((pr) => `${pr.number}:${pr.head_sha ?? ""}`)
    .join(",")}`;
  const [answer, setAnswer] = useState<{ repoId: string; changes: ReviewChange[] }>({
    repoId,
    changes: [],
  });

  useEffect(() => {
    if (listed.length === 0) return;
    let live = true;
    listReviewChanges(repoId, listed).then(
      (changes) => live && setAnswer({ repoId, changes }),
      // The rows read "new changes" without a count.
      (e: unknown) => console.warn("[review] could not count new commits:", e),
    );
    return () => {
      live = false;
    };
    // `key` stands for the list: its identity changes on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);

  return answer.repoId === repoId ? answer.changes : NONE;
}

const NONE: readonly ReviewChange[] = [];
