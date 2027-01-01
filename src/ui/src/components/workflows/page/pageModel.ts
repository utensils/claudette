// Pure helpers behind the Workflows page.
import type { TFunction } from "i18next";
import type { ListedBot } from "../../../types/bots";
import type { ListedWorkflow, WorkflowDefinition, WorkflowSource } from "../../../types/workflowDefinitions";
import { readableName, stepTitle, workflowTitle } from "../../../utils/readableName";
import { handleKey } from "../../settings/bots/botModel";
import type { IconName } from "../../ui/glyphs.generated";
import { ASK_OWNER, describeStep, readWorkflow, topology, type WorkflowModel } from "../map";
import { revealHidden } from "../../../utils/revealInvisible";

/** The order the groups are shown in. */
export const GROUPS: readonly WorkflowSource[] = ["app", "repository", "builtin"];

export interface Row {
  /** Rows can share an id (overridden, or unreadable with none), so not the id. */
  key: string;
  listed: ListedWorkflow;
}

export function rowsOf(workflows: readonly ListedWorkflow[]): Row[] {
  const seen = new Map<string, number>();
  return workflows.map((listed) => {
    const base = `${listed.source}:${listed.id}:${listed.origin_path ?? ""}`;
    const nth = seen.get(base) ?? 0;
    seen.set(base, nth + 1);
    return { key: nth === 0 ? base : `${base}#${nth}`, listed };
  });
}

/** What the map can draw: the parsed definition, or whatever of a broken one parses. */
export function rawDefinition(listed: ListedWorkflow): unknown {
  if (listed.definition) return listed.definition;
  try {
    return listed.raw_json ? JSON.parse(listed.raw_json) : null;
  } catch {
    return null;
  }
}

/** The ids of the workflows that ship with Claudette, which have translations. */
const BUILTINS = new Set(["plan-to-pr", "review-and-fix", "quick-review"]);

type Loose = (key: string, options?: Record<string, unknown>) => string;

/**
 * `definition` with a built-in's title, description and step titles in the
 * reader's language. Only for showing: copies, exports and JSON keep what is
 * written. Anything that is not built in is returned as it is.
 */
export function localized(
  t: TFunction<"workflows">,
  source: WorkflowSource,
  definition: WorkflowDefinition,
): WorkflowDefinition {
  if (source !== "builtin" || !BUILTINS.has(definition.id)) return definition;
  const say = t as unknown as Loose;
  const base = `builtin.${definition.id}`;
  return {
    ...definition,
    title: say(`${base}.title`, { defaultValue: workflowTitle(definition) }),
    description: say(`${base}.description`, { defaultValue: definition.description ?? "" }),
    steps: Object.fromEntries(
      Object.entries(definition.steps).map(([id, step]) => [
        id,
        { ...step, title: say(`${base}.steps.${id}`, { defaultValue: stepTitle(id, step) }) },
      ]),
    ),
  };
}

export function titleOf(definition: unknown, listed: Pick<ListedWorkflow, "id">): string {
  const model = readWorkflow(definition);
  return model.title ?? revealHidden(readableName(listed.id) || listed.id);
}

export function descriptionOf(definition: unknown): string | null {
  const text = (definition as { description?: unknown } | null)?.description;
  return typeof text === "string" && text.trim() ? revealHidden(text) : null;
}

/** The bots as seen from the repository; null while they cannot be read. */
export interface BotView {
  bots: ListedBot[];
  /** The repository's bots could not be read, so one not found may exist. */
  partial: boolean;
}

/** When the owner is asked: on the usual path, on some results, only when a
 *  step fails or runs out of rounds, or never. */
export type Asks = "usual" | "maybe" | "trouble" | "never";

export interface Summary {
  /** Steps that do something: not the ends. */
  steps: number;
  /** Times the usual path stops for the owner. */
  gates: number;
  asks: Asks;
  /** Claimed only when every bot is known and can only read. */
  neverEdits: boolean;
}

function asksOf(model: WorkflowModel, gates: number): Asks {
  if (gates > 0) return "usual";
  const steps = [...model.steps.values()];
  const chosen = steps.some(
    (s) => s.kind === "gate" || s.routes.some((r) => r.outcome !== null && r.to === ASK_OWNER),
  );
  if (chosen) return "maybe";
  // Past a limit, and on any failure, the engine may ask (`enter`, `give_up`).
  const failureAsks = model.failTarget === ASK_OWNER || !model.steps.has(model.failTarget);
  const trouble = steps.some(
    (s) =>
      s.kind === "unknown" ||
      s.routes.some((r) => r.outcome === null && r.to === ASK_OWNER) ||
      (s.kind !== "end" && failureAsks),
  );
  return trouble ? "trouble" : "never";
}

export function summaryOf(model: WorkflowModel, view: BotView | null): Summary {
  const steps = [...model.steps.values()];
  const gates = topology(model).main.filter((n) => n.step?.kind === "gate").length;
  // A step's `access` is what it asks for; only the bot's own access binds it.
  const onlyReads = (handle: string) => {
    const bot = view ? botFor(view.bots, handle) : undefined;
    return !!view && !botTrouble(view, handle) && (bot?.access === "readonly" || bot?.access === "review");
  };
  return {
    steps: steps.filter((s) => s.kind !== "end").length,
    gates,
    asks: asksOf(model, gates),
    neverEdits: steps.every(
      (s) =>
        s.kind === "end" ||
        s.kind === "gate" ||
        (s.kind === "agents" && !s.writes && !s.chooser && s.agents.length > 0 && s.agents.every(onlyReads)),
    ),
  };
}

export interface StripStep {
  key: string;
  icon: IconName;
  look: string;
}

/** The most tiles the strip in a row draws. */
export const MAX_STRIP = 8;

/** The usual path, start to end, without the ends. */
export function stripOf(t: TFunction<"workflowMap">, model: WorkflowModel): StripStep[] {
  return topology(model)
    .main.filter((node) => node.step?.kind !== "end")
    .slice(0, MAX_STRIP)
    .map((node) => {
      const { key, icon, look } = describeStep(t, model, node);
      return { key, icon, look };
    });
}

/** How a bot's access and what a step asks of it disagree, if they do. The
 *  engine does not hold a bot to the step's access. */
export function accessMismatch(bot: ListedBot | undefined, writes: boolean): "can_edit" | "cannot_edit" | null {
  if (bot?.access == null) return null;
  const edits = bot.access === "standard" || bot.access === "full";
  return edits === writes ? null : writes ? "cannot_edit" : "can_edit";
}

/** Why a bot a step names cannot be used here. */
export type BotTrouble = "missing" | "approval" | "unusable";

export function botFor(bots: readonly ListedBot[], handle: string): ListedBot | undefined {
  const wanted = handleKey(handle);
  return bots.find((b) => !b.shadowed_by && handleKey(b.handle) === wanted);
}

export function botTrouble(view: BotView, handle: string): BotTrouble | null {
  const bot = botFor(view.bots, handle);
  if (!bot) return view.partial ? null : "missing";
  if (bot.approval === "needed" || bot.approval === "outdated") return "approval";
  return bot.access === null ? "unusable" : null;
}

/** Every handle the workflow names that cannot be used, in the order met. */
export function troubledBots(view: BotView, model: WorkflowModel): { handle: string; trouble: BotTrouble }[] {
  const handles = new Map<string, string>();
  for (const step of model.steps.values()) {
    for (const handle of step.agents) handles.set(handleKey(handle), handle);
  }
  return [...handles.values()].flatMap((handle) => {
    const trouble = botTrouble(view, handle);
    return trouble ? [{ handle, trouble }] : [];
  });
}

/** `definition` with every use of the bot `from` replaced by `to`. */
export function swapBot(definition: WorkflowDefinition, from: string, to: string): WorkflowDefinition {
  const old = handleKey(from);
  return {
    ...definition,
    steps: Object.fromEntries(
      Object.entries(definition.steps).map(([id, step]) => {
        if (step.type !== "agents" || !step.use?.some((h) => handleKey(h) === old)) return [id, step];
        const use = step.use.map((h) => (handleKey(h) === old ? to : h));
        return [id, { ...step, use: [...new Set(use)] }];
      }),
    ),
  };
}

/** How often a step that gives no result is tried again (`FailurePolicy` in `format.rs`). */
export function retriesOf(definition: unknown): number {
  const retry = (definition as { defaults?: { failed?: { retry?: unknown } } } | null)?.defaults?.failed?.retry;
  return typeof retry === "number" ? retry : 1;
}
