/** What the run page says about a run, worked out from what the backend sends. */
import type { TFunction } from "i18next";
import { ASK_OWNER_TARGET as ASK_OWNER, type WorkflowDefinition } from "../../../types/workflowDefinitions";
import type {
  WorkflowRunAgent,
  WorkflowRunDetail,
  WorkflowRunProblem,
  WorkflowStepState,
  WorkflowStepVisit,
} from "../../../types/workflowRuns";
import { readableName } from "../../../utils/readableName";
import { revealHidden } from "../../../utils/revealInvisible";
import { botName } from "../../chat/bots/botRunModel";
import { storedTimeMs } from "../../chat/proposalPlacement";
import { localized } from "../page/pageModel";
import { answerWord } from "./answerWords";
import { openedText, progressText } from "./pullRequestText";

/** The translators the wording needs. */
export interface RunWords {
  t: TFunction<"workflowRun">;
  /** For the built-in workflows' names and the answers. */
  tw: TFunction<"workflows">;
}

/** The run's own copy of its workflow, in the reader's language. */
export function definitionOf(tw: TFunction<"workflows">, run: WorkflowRunDetail): WorkflowDefinition | undefined {
  return run.workflow ? localized(tw, run.workflow.source, run.workflow.definition) : undefined;
}

export function agentName(agent: WorkflowRunAgent): string {
  return revealHidden(botName(agent));
}

/** A workflow that ends itself anywhere but at a "done" end was stopped there,
 *  though the engine calls the visit done. */
export function visitStatus(
  definition: WorkflowDefinition | undefined,
  visit: Pick<WorkflowStepVisit, "step" | "status">,
): WorkflowStepVisit["status"] {
  const step = definition?.steps[visit.step];
  return visit.status === "done" && step?.type === "end" && step.stage !== "done" ? "stopped" : visit.status;
}

export function stepTitle(definition: WorkflowDefinition | undefined, id: string): string {
  const title = definition?.steps[id]?.title;
  return revealHidden(title || readableName(id) || id);
}

/** Names what is typed to one question. An action's id is only unique within
 *  its run. */
export const draftKey = (runId: string, actionId: string) => JSON.stringify([runId, actionId]);

/** "Round 2 of 3" for a step with a limit, as the run counts it: a step that
 *  began again because the commit moved spends no round. Nothing for a first
 *  round with no limit. */
export function roundText(t: TFunction<"workflowRun">, state: WorkflowStepState | undefined): string | null {
  if (!state || state.round === 0) return null;
  if (state.rounds) return t("round_of", { round: state.rounds.used, max: state.rounds.limit });
  return state.round > 1 ? t("round", { round: state.round }) : null;
}

/** Whether the owner is asked before anything is pushed, as the run says. */
export function pushNote(t: TFunction<"workflowRun">, asks: boolean | null | undefined): string | null {
  if (asks === null || asks === undefined) return null;
  return t(asks ? "asks_before_push" : "pushes_without_asking");
}

/** The newest try of each bot at one visit. */
export function agentsOfVisit(agents: readonly WorkflowRunAgent[], visit: number): WorkflowRunAgent[] {
  const newest = new Map<string, WorkflowRunAgent>();
  for (const agent of agents) {
    if (agent.visit !== visit) continue;
    const known = newest.get(agent.bot);
    if (!known || agent.attempt >= known.attempt) newest.set(agent.bot, agent);
  }
  return [...newest.values()];
}

const record = (v: unknown): Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v) ? (v as Record<string, unknown>) : {};
const text = (v: unknown): string => (typeof v === "string" ? v : "");
const list = (v: unknown): unknown[] => (Array.isArray(v) ? v : []);

export interface Finding {
  reviewers: string[];
  priority: string;
  path: string;
  line: number | null;
  words: { scenario: string; fix: string }[];
}

/** The problems found at a visit: combined where the run combined them, and
 *  otherwise each reviewer's own. */
export function findingsOfVisit(run: WorkflowRunDetail, visit: WorkflowStepVisit): Finding[] {
  const agents = agentsOfVisit(run.agents, visit.visit);
  const names = new Map(agents.map((a) => [a.bot, agentName(a)]));
  if (visit.combined) {
    return visit.combined.findings.map((f) => ({
      reviewers: f.raised_by.map((h) => names.get(h) ?? revealHidden(h)),
      priority: revealHidden(f.priority ?? ""),
      path: f.path,
      line: f.line,
      words: f.raised.map((r) => ({ scenario: r.scenario, fix: r.fix })),
    }));
  }
  return agents.flatMap((agent) =>
    list(record(agent.report).blocking).map((raw) => {
      const f = record(raw);
      return {
        reviewers: [agentName(agent)],
        priority: revealHidden(text(f.priority)),
        path: text(f.path),
        line: typeof f.line === "number" ? f.line : null,
        words: [{ scenario: text(f.scenario), fix: text(f.fix) }],
      };
    }),
  );
}

/** What one agent answered, as plain text. Empty for a review without remarks. */
export function reportText(report: unknown): string {
  if (typeof report === "string") return report;
  if (report === null || report === undefined) return "";
  const r = record(report);
  if (text(r.plan)) return text(r.plan);
  if (text(r.text)) return text(r.text);
  if (!text(r.summary)) return JSON.stringify(report, null, 2) ?? "";
  const more = [...list(r.nits), ...list(r.decisions), ...list(r.unverified)].map(text).filter(Boolean);
  return [text(r.summary), ...more.map((line) => `- ${line}`)].join("\n");
}

const REPORTS_PLAN = (definition: WorkflowDefinition | undefined, step: string) => {
  const found = definition?.steps[step];
  return found?.type === "agents" && found.report === "plan";
};

/** The plan written at a visit. */
export function planOfVisit(
  run: WorkflowRunDetail,
  definition: WorkflowDefinition | undefined,
  visit: WorkflowStepVisit,
): string | null {
  if (!REPORTS_PLAN(definition, visit.step)) return null;
  const plan = agentsOfVisit(run.agents, visit.visit).map((a) => text(record(a.report).plan));
  return plan.find(Boolean) ?? null;
}

/** Why the run asks, or why a step went wrong. */
export function problemText(
  t: TFunction<"workflowRun">,
  problem: WorkflowRunProblem | null,
  nameOf: (handle: string) => string,
): string {
  const reason = revealHidden(problem?.reason ?? "");
  switch (problem?.why) {
    case "agents_failed":
      return t("problem.agents_failed", { names: Object.keys(problem.agents ?? {}).map(nameOf).join(", ") });
    case "action_failed":
      if (reason === "workspace_not_trusted") return t("problem.not_trusted");
      return reason === "interrupted"
        ? t("problem.interrupted")
        : reason === "time_limit"
          ? t("problem.time_limit")
          : t("problem.action_failed", { reason });
    case "commit_failed":
      return t("problem.commit_failed", { reason });
    case "choice_failed":
      return t("problem.choice_failed", { reason });
    case "unhandled_outcome":
      return t("problem.unhandled_outcome");
    case "asked":
      return t("problem.asked");
    case "rounds_exhausted":
      return t("problem.rounds_exhausted");
    case "commit_kept_moving":
      return t("problem.commit_kept_moving");
    default:
      return t("problem.other");
  }
}

/** An answer given at `visit`, in the words its button had: with results
 *  missing, "approve" only ran them. */
export function answeredWord(
  tw: TFunction<"workflows">,
  definition: WorkflowDefinition | undefined,
  visit: WorkflowStepVisit | undefined,
  answer: string,
): string {
  const missing = (visit?.shown?.missing.length ?? 0) > 0;
  return answerWord(tw, answer, { definition, stepId: visit?.step ?? null, missing });
}

/** How one visit went, in a few words. */
export function visitText(
  words: RunWords,
  run: WorkflowRunDetail,
  definition: WorkflowDefinition | undefined,
  visit: WorkflowStepVisit,
): string {
  const { t, tw } = words;
  const answered = () => t("you_answered", { answer: answeredWord(tw, definition, visit, visit.outcome!) });
  if (visit.kind === "ask_owner") return visit.outcome ? answered() : t("asked_how");
  const step = definition?.steps[visit.step];
  if (step?.type === "gate" && visit.outcome) return answered();
  switch (visitStatus(definition, visit)) {
    case "running":
      if (run.waiting_for !== null) return t("phase.waiting");
      if (visit.pull_request) return progressText(words, visit.pull_request);
      return t(step?.type === "command" ? "command.running" : "step.running");
    case "needs_owner":
      return t("step.needs_owner");
    case "replaced":
      return t("step.replaced");
    case "stopped":
      return t("step.stopped");
    case "not_reached":
      return t("step.not_reached");
    default:
      break;
  }
  if (step?.type === "command") {
    const outcome = visit.command?.outcome;
    if (outcome?.type === "passed") return t("passed");
    if (outcome?.type === "failed") return t("command.failed", { code: outcome.exit_code });
    if (outcome?.type === "no_result" || (!outcome && !visit.outcome && visit.status === "problem")) {
      return t("no_result");
    }
  }
  const opened = visit.pull_request?.pull_request;
  if (opened && visit.outcome === "created") return openedText(words, opened);
  switch (visit.outcome) {
    case "ready":
      return t("plan_written");
    case "clean":
      return t("review_clean");
    case "blocking": {
      const count = findingsOfVisit(run, visit).length;
      return count > 0 ? t("found_problems", { count }) : t("found_problems_unknown");
    }
    case "passed":
      return t("passed");
    case "failed":
      return t("not_passed");
    case "needs_decision":
      return t("needs_decision");
    case "blocked":
      return t("blocked");
    case "created":
      return t("pr_created");
    default:
      return t(visit.status === "problem" ? "step.problem" : "step.done");
  }
}

export const lineKey = (from: string | null, to: string | null) => JSON.stringify([from, to]);

/** One visit's way on, as the run says it. */
export function exitOf(definition: WorkflowDefinition | undefined, visit: WorkflowStepVisit) {
  // The run asked about a step: the answer is no line of the definition.
  if (visit.kind !== "step" || !visit.next) return null;
  const step = definition?.steps[visit.step];
  const on = step && step.type !== "end" ? step.on : undefined;
  const byOutcome = visit.counted && visit.outcome !== null && on?.[visit.outcome] === visit.next;
  return {
    /** The line's far end as the map names it: null is the built-in question. */
    to: visit.next === ASK_OWNER ? null : visit.next,
    next: visit.next,
    /** The result took its own line. */
    byOutcome,
  };
}

/** The lines the run took, named by their ends as the map names them. */
export function takenLines(
  definition: WorkflowDefinition | undefined,
  history: readonly WorkflowStepVisit[],
): Set<string> {
  const taken = new Set<string>();
  for (const visit of history) {
    const exit = exitOf(definition, visit);
    if (exit) taken.add(lineKey(visit.step, exit.to));
  }
  return taken;
}

/** How long from `start` to `end`, or to `now`. Null when unreadable. */
export function secondsBetween(start: string, end: string | null, now: number): number | null {
  const from = storedTimeMs(start);
  const to = end === null ? now : storedTimeMs(end);
  return Number.isNaN(from) || Number.isNaN(to) ? null : Math.max(0, (to - from) / 1000);
}

/** Why a run that is over ended. */
export function endText(
  t: TFunction<"workflowRun">,
  run: WorkflowRunDetail,
  definition: WorkflowDefinition | undefined,
): string {
  switch (run.end_reason) {
    case "session_deleted":
      return t("ended.session_deleted");
    case "agent_session_deleted":
      return t("ended.agent_session_deleted");
    case "invalid_definition":
      return t("ended.invalid_definition");
    case "unreadable":
    case "inconsistent":
      return t("ended.unreadable");
    case "missing_bot":
      return t("ended.missing_bot");
    default:
      break;
  }
  if (run.error) return revealHidden(run.error);
  const last = run.history[run.history.length - 1];
  const step = last && definition?.steps[last.step];
  if (step?.type === "end") {
    return step.stage === "done" ? t("ended.finished") : t("ended.at_step", { step: stepTitle(definition, last.step) });
  }
  if (run.status === "failed") return t("ended.failed");
  return run.status === "stopped" ? t("ended.stopped") : "";
}
