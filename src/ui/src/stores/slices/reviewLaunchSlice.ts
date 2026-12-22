import type { StateCreator } from "zustand";
import type { AppState } from "../useAppStore";

/** What one "Review" click asks for. Omitted fields take the project's
 *  settings. */
export interface ReviewLaunchArgs {
  repoId: string;
  number: number;
  note?: string;
  model?: string;
  backendId?: string;
  effort?: string;
}

/** The UI's own state of a click, between it and the backend's answer. */
export type ReviewLaunch =
  | { status: "pending" }
  | { status: "failed"; error: string; args: ReviewLaunchArgs; failedAt: number };

export interface ReviewLaunchSlice {
  /** Keyed by `reviewLaunchKey`. Held here, not in a row, so that rows
   *  filtered away and back keep it. */
  reviewLaunches: Record<string, ReviewLaunch>;
  /** Workspaces made by a click whose setup script was not run. */
  reviewSetupSkipped: Record<string, true>;
  /** Claims the pull request. `false` when a start is already under way, so a
   *  second click in the same tick does nothing. */
  beginReviewLaunch: (key: string) => boolean;
  failReviewLaunch: (key: string, error: string, args: ReviewLaunchArgs) => void;
  endReviewLaunch: (key: string) => void;
  markReviewSetupSkipped: (workspaceId: string) => void;
}

export function reviewLaunchKey(repoId: string, number: number): string {
  return `${repoId}#${number}`;
}

export const createReviewLaunchSlice: StateCreator<
  AppState,
  [],
  [],
  ReviewLaunchSlice
> = (set, get) => ({
  reviewLaunches: {},
  reviewSetupSkipped: {},
  beginReviewLaunch: (key) => {
    if (get().reviewLaunches[key]?.status === "pending") return false;
    set((s) => ({
      reviewLaunches: { ...s.reviewLaunches, [key]: { status: "pending" } },
    }));
    return true;
  },
  failReviewLaunch: (key, error, args) =>
    set((s) => ({
      reviewLaunches: {
        ...s.reviewLaunches,
        [key]: { status: "failed", error, args, failedAt: Date.now() },
      },
    })),
  endReviewLaunch: (key) =>
    set((s) => {
      const { [key]: _ended, ...rest } = s.reviewLaunches;
      return { reviewLaunches: rest };
    }),
  markReviewSetupSkipped: (workspaceId) =>
    set((s) => ({
      reviewSetupSkipped: { ...s.reviewSetupSkipped, [workspaceId]: true },
    })),
});
