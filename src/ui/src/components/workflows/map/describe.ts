/** Every word the map and list show, in the reader's language. */
import type { TFunction } from "i18next";
import { readableName } from "../../../utils/readableName";
import type { IconName } from "../../ui/glyphs.generated";
import { ASK_OWNER, type ModelStep, type WorkflowModel } from "./model";
import type { Link, MapNode, Topology } from "./topology";
import { ASK_KEY, stepKey } from "./topology";

/** An id that is all separators keeps its own spelling rather than none. */
export const nameOf = (id: string) => readableName(id) || id;

export type StepLook = "bot" | "person" | "command" | "scm" | "end" | "broken";

export interface StepText {
  key: string;
  /** Null for the built-in `ask_owner` gate. */
  id: string | null;
  look: StepLook;
  icon: IconName;
  title: string;
  subtitle: string | null;
  /** The subtitle is a command line. */
  code: boolean;
  editsFiles: boolean;
  /** An end that finishes the work. */
  finishes: boolean;
  /** What kind of step it is, for a screen reader. */
  kind: string;
  /** "Clean leads to You approve", one per result. */
  leads: { result: string; target: string; missing: boolean }[];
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

/** A line's label. A step's only result needs none, unless a person picks it. */
export function linkLabel(t: TFunction<"workflowMap">, model: WorkflowModel, link: Link): string | null {
  const step = link.from === ASK_KEY ? undefined : model.steps.get(link.from.slice(2));
  const only = step && step.kind !== "gate" && step.routes.filter((r) => r.outcome !== null).length === 1;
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
      code: false,
      editsFiles: false,
      finishes: false,
      kind: t("kind.gate"),
      leads: [],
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
    code: step.kind === "command",
    editsFiles: step.writes,
    finishes,
    kind: t(`kind.${step.kind}`),
    leads: step.routes.map(({ outcome, to }) => {
      const target = model.steps.get(to);
      const asks = to === ASK_OWNER;
      return {
        result: resultName(t, outcome),
        target: asks ? t("ask_owner") : target ? stepTitle(target) : to,
        missing: !asks && !target,
      };
    }),
  };
}

export interface MapText {
  steps: Map<string, StepText>;
  labels: Map<string, string>;
  start: string;
}

export function describeMap(t: TFunction<"workflowMap">, model: WorkflowModel, topology: Topology): MapText {
  const steps = new Map<string, StepText>();
  for (const node of [...topology.main, ...topology.side, ...topology.lost]) {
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
  return { steps, labels, start: t("your_request") };
}
