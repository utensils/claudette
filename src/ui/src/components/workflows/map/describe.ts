/** Every word the map and list show, in the reader's language. */
import type { TFunction } from "i18next";
import { readableName } from "../../../utils/readableName";
import type { IconName } from "../../ui/glyphs.generated";
import { revealHidden } from "../../../utils/revealInvisible";
import { ASK_OWNER, type ModelStep, type WorkflowModel } from "./model";
import type { Link, MapNode, Topology } from "./topology";
import { ASK_KEY, stepKey } from "./topology";

/** An id that is all separators keeps its own spelling rather than none. */
export const nameOf = (id: string) => revealHidden(readableName(id) || id);

/** A file may be large and broken, so what is shown of it is bounded. A map
 *  is never cut short: these are above the sizes it is drawn for. */
export const MAX_LISTED = 100;
export const MAX_LEADS = 12;

export type StepLook = "bot" | "person" | "command" | "scm" | "end" | "broken";

export interface StepText {
  key: string;
  /** Null for the built-in `ask_owner` gate. */
  id: string | null;
  look: StepLook;
  icon: IconName;
  title: string;
  subtitle: string | null;
  /** It runs only once a person has approved, said under a command line. */
  note: string | null;
  /** Where the results that draw no line go. */
  unhandled: string | null;
  /** The subtitle is a command line. */
  code: boolean;
  editsFiles: boolean;
  /** An end that finishes the work. */
  finishes: boolean;
  /** What kind of step it is, for a screen reader. */
  kind: string;
  /** "Clean leads to You approve", one per result. */
  leads: { result: string; target: string; missing: boolean }[];
  /** Results left out of `leads` to keep the page small. */
  moreLeads: number;
}

const RESULT_KEYS = new Map([
  ["approve", "approve"],
  ["revise", "revise"],
  ["one_more", "one_more"],
  ["accept", "accept"],
  ["request_changes", "request_changes"],
  ["stop", "stop"],
  ["retry", "retry"],
  ["pass", "pass"],
  ["passed", "pass"],
  ["fail", "fail"],
  ["failed", "fail"],
  ["clean", "clean"],
  ["blocking", "blocking"],
  ["completed", "completed"],
  ["blocked", "blocked"],
  ["needs_decision", "needs_decision"],
  ["ready", "ready"],
  ["answered", "answered"],
  ["created", "created"],
]);

export function resultName(t: TFunction<"workflowMap">, outcome: string | null): string {
  if (outcome === null) return t("result.exhausted");
  const key = RESULT_KEYS.get(outcome);
  return key ? t(`result.${key}` as "result.approve") : nameOf(outcome);
}

/** A line's label. It is left out only where the step can have no other
 *  result, so the line is always taken. */
export function linkLabel(t: TFunction<"workflowMap">, model: WorkflowModel, link: Link): string | null {
  const step = link.from === ASK_KEY ? undefined : model.steps.get(link.from.slice(2));
  const only = step?.outcomes?.length === 1;
  if (only && !link.outcomes.includes(null)) return null;
  return [...new Set(link.outcomes.map((o) => resultName(t, o)))].join(t("join"));
}

const LOOKS: Record<ModelStep["kind"], { look: StepLook; icon: IconName }> = {
  agents: { look: "bot", icon: "sub-agent" },
  gate: { look: "person", icon: "person" },
  command: { look: "command", icon: "terminal" },
  scm: { look: "scm", icon: "pull-request" },
  end: { look: "end", icon: "stop" },
  unknown: { look: "broken", icon: "warning" },
};

function subtitle(t: TFunction<"workflowMap">, step: ModelStep): string | null {
  switch (step.kind) {
    case "agents": {
      const who = step.chooser
        ? t("picked_by", { name: nameOf(step.chooser) })
        : step.agents.map(nameOf).join(t("join"));
      const limit = step.maxRounds === null ? null : t("round_limit", { rounds: step.maxRounds });
      return [who, limit].filter(Boolean).join(" · ") || null;
    }
    case "gate":
      return t("waits_for_you");
    case "command":
      return step.run.join(" ") || null;
    case "scm":
      if (step.needsApproval) return t("after_approval");
      return step.action ? nameOf(step.action) : null;
    default:
      return null;
  }
}

const stepTitle = (step: ModelStep) => step.title ?? nameOf(step.id);

/** A result the step can have but does not handle is a failure, so it follows
 *  `defaults.failed.then` (see `leave` in `engine.rs`). */
function unhandled(t: TFunction<"workflowMap">, model: WorkflowModel, step: ModelStep): string | null {
  const handled = new Set(step.routes.map((r) => r.outcome));
  const left = (step.outcomes ?? []).filter((o) => !handled.has(o));
  if (left.length === 0) return null;
  const results = left.map((o) => resultName(t, o)).join(t("join"));
  if (model.failTarget === ASK_OWNER) return t("unhandled_asks", { results });
  const target = model.steps.get(model.failTarget);
  return target
    ? t("unhandled_goes", { results, target: stepTitle(target) })
    : t("missing_target", { result: results, target: revealHidden(model.failTarget) });
}

export function describeStep(t: TFunction<"workflowMap">, model: WorkflowModel, node: MapNode): StepText {
  const { key, step } = node;
  if (!step) {
    return {
      key,
      id: null,
      look: "person",
      icon: "person",
      title: t("ask_owner"),
      subtitle: t("ask_owner_detail"),
      note: null,
      unhandled: null,
      code: false,
      editsFiles: false,
      finishes: false,
      kind: t("kind.gate"),
      leads: [],
      moreLeads: 0,
    };
  }
  const finishes = step.kind === "end" && step.stage === "done";
  const { look, icon } = LOOKS[step.kind];
  return {
    key,
    id: step.id,
    look,
    icon: finishes ? "check" : icon,
    title: stepTitle(step),
    subtitle: subtitle(t, step),
    note: step.kind === "command" && step.needsApproval ? t("after_approval") : null,
    unhandled: unhandled(t, model, step),
    code: step.kind === "command",
    editsFiles: step.writes,
    finishes,
    kind: t(`kind.${step.kind}`),
    moreLeads: Math.max(0, step.routes.length - MAX_LEADS),
    leads: step.routes.slice(0, MAX_LEADS).map(({ outcome, to }) => {
      const target = model.steps.get(to);
      const asks = to === ASK_OWNER;
      return {
        result: resultName(t, outcome),
        target: asks ? t("ask_owner") : target ? stepTitle(target) : revealHidden(to),
        missing: !asks && !target,
      };
    }),
  };
}

export interface MapText {
  steps: Map<string, StepText>;
  labels: Map<string, string>;
  start: string;
  /** Steps left out of the list. */
  more: number;
}

export function describeMap(t: TFunction<"workflowMap">, model: WorkflowModel, topology: Topology): MapText {
  const steps = new Map<string, StepText>();
  for (const node of [...topology.main, ...topology.side, ...topology.lost].slice(0, MAX_LISTED)) {
    const described = describeStep(t, model, node);
    // Failures get no lines, so the step they go to says so.
    if (node.step && node.key === stepKey(model.failTarget)) {
      described.subtitle = [described.subtitle, t("runs_on_failure")].filter(Boolean).join(" · ");
    }
    steps.set(node.key, described);
  }
  const labels = new Map<string, string>();
  for (const link of topology.links) {
    const label = linkLabel(t, model, link);
    if (label !== null) labels.set(link.id, label);
  }
  const total = topology.main.length + topology.side.length + topology.lost.length;
  return { steps, labels, start: t("your_request"), more: total - steps.size };
}
