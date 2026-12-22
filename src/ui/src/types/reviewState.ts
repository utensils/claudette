/** Mirrors `ReviewRunState` in `src/ops/review_runs.rs`.
 *  - `running`: from the launch to the end, pauses for the user included
 *  - `finished`: the commit was recorded as reviewed
 *  - `waiting`: its turn ended on a question or plan; the answer continues the
 *    chat, but nothing is recorded as reviewed
 *  - `stopped`: by the user
 *  - `failed`: ended any other way before it was done */
export type ReviewRunState = "running" | "finished" | "waiting" | "stopped" | "failed";

export interface ReviewRun {
  chat_session_id: string;
  state: ReviewRunState;
  /** The commit under review. */
  head_sha: string;
  /** RFC 3339. */
  started_at: string;
  ended_at: string | null;
}

/** A review whose pull request has another head now. Mirrors `ReviewChange`
 *  in `src/ops/review_changes.rs`. */
export type ReviewChange = {
  workspace_id: string;
  number: number;
  /** The commits compared: ignore the answer once the link's `reviewed_sha`
   *  or the pull request's `head_sha` is another. */
  reviewed_sha: string;
  head_sha: string;
} & (
  | { status: "counted"; count: number }
  /** A force push dropped the reviewed commit. */
  | { status: "not_countable" }
  /** The new commits could not be fetched. */
  | { status: "unknown" }
);
