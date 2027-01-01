/** The words for the step that pushes and opens a pull request. Namespace
 *  `workflowRun`. */
import type {
  WorkflowPullRequest,
  WorkflowRunDetail,
  WorkflowStepVisit,
  WorkflowVisitPullRequest,
} from "../../../types/workflowRuns";
import { revealHidden } from "../../../utils/revealInvisible";
import type { CommandProblem } from "./commandText";
import type { RunWords } from "./runModel";

/** The codes of `src/git/push.rs` and `src/workflow/pull_request.rs` that have words of their own. */
const CODES = [
  "no_remote",
  "base_on_other_remote",
  "invalid_name",
  "protected_branch",
  "wrong_branch",
  "branch_moved",
  "uncommitted_changes",
  "remote_unreachable",
  "push_failed",
  "several_push_urls",
  "git_failed",
  "workspace_not_trusted",
  "approval_outdated",
  "remote_moved",
  "no_provider",
  "provider_cannot",
  "provider_refused",
  "provider_failed",
  "provider_tool_missing",
  "database_failed",
  "may_be_open",
  "at_other_commit",
] as const;

const isCode = (code: string): code is (typeof CODES)[number] => (CODES as readonly string[]).includes(code);

type Pushed = "yes" | "maybe" | "no";

const pushedBy = (shown: WorkflowVisitPullRequest): Pushed =>
  shown.phase === "preparing" ? "no" : shown.phase === "pushing" ? "maybe" : "yes";

/** What there is on the remote, counting the tries before this one. */
function pushedText(words: RunWords, run: Pick<WorkflowRunDetail, "history">, visit: WorkflowStepVisit): string | null {
  const shown = visit.pull_request;
  if (!shown) return null;
  const { t } = words;
  // Only a try that got past the push can leave a pull request unseen.
  if (shown.problem?.may_be_open || shown.problem?.code === "remote_moved") return t("pull_request.pushed.yes");
  const now = pushedBy(shown);
  if (now !== "no") return t(`pull_request.pushed.${now}`);
  const earlier = run.history
    .filter((v) => v.step === visit.step && v.visit < visit.visit && v.pull_request)
    .map((v) => pushedBy(v.pull_request!));
  if (earlier.includes("yes")) return t("pull_request.pushed.earlier");
  return t(earlier.includes("maybe") ? "pull_request.pushed.maybe" : "pull_request.pushed.no");
}

/** One sentence on a code, also one a newer version wrote. */
export function whyNoPullRequest(t: RunWords["t"], code: string): string {
  return isCode(code) ? t(`pull_request.why.${code}`) : t("pull_request.why.other", { code: revealHidden(code) });
}

/** Why there is no pull request, and what the answers do about it. */
export function noPullRequest(
  words: RunWords,
  run: Pick<WorkflowRunDetail, "history">,
  code: string,
  visit: WorkflowStepVisit | null,
): CommandProblem {
  const { t, tw } = words;
  const answers = { retry: tw("answers.retry"), stop: tw("answers.stop") };
  const problem = visit?.pull_request?.problem;
  const same = problem?.code === code ? problem : null;
  const mayBeOpen = same?.may_be_open ?? (code === "may_be_open" || code === "at_other_commit");
  const pushed = visit ? pushedText(words, run, visit) : null;
  return {
    what: whyNoPullRequest(t, code),
    also: [...(pushed ? [pushed] : []), ...(mayBeOpen ? [t("pull_request.look")] : [])],
    next: t(code === "workspace_not_trusted" ? "pull_request.next.not_trusted" : "pull_request.next.usual", answers),
    files: [],
    more: 0,
    error: same?.text ? revealHidden(same.text) : null,
  };
}

/** How far the step at work is. */
export function progressText(words: RunWords, shown: WorkflowVisitPullRequest): string {
  const { t } = words;
  if (shown.phase === "pushing" && shown.branch !== null) {
    return t("pull_request.phase.pushing_to", { branch: revealHidden(shown.branch) });
  }
  return t(`pull_request.phase.${shown.phase}`);
}

/** What a step that ended with a pull request did. */
export function openedText(words: RunWords, pr: WorkflowPullRequest): string {
  return words.t(pr.created ? "pull_request.opened" : "pull_request.used", { number: pr.number });
}
