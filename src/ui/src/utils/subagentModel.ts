/**
 * Display rules for the model a subagent runs on.
 *
 * The model id comes from the backend's resolution (Agent tool input, then
 * the agent definition, then the parent session), refined by the concrete
 * id the subagent's own messages report, or from a native provider (Codex)
 * as reported. Nothing here guesses a model: an id with no known name is
 * shown as it came.
 */

/** Which rule chose the model; mirrors `SubagentModelSource` in Rust. */
export type SubagentModelSource = "input" | "definition" | "parent" | "provider";

export const SUBAGENT_MODEL_SOURCES: readonly SubagentModelSource[] = [
  "input",
  "definition",
  "parent",
  "provider",
];

export function isSubagentModelSource(value: unknown): value is SubagentModelSource {
  return typeof value === "string" && (SUBAGENT_MODEL_SOURCES as readonly string[]).includes(value);
}

/** Swatch family. Each gets a quiet, non-coral swatch (coral is "running"). */
export type ModelFamily = "opus" | "sonnet" | "haiku" | "fable" | "mythos" | "other";

/** Current Claude models by concrete id. */
const CLAUDE_MODEL_NAMES: Readonly<Record<string, string>> = {
  "claude-opus-5-6": "Opus 5.6",
  "claude-sonnet-5-6": "Sonnet 5.6",
  "claude-opus-5-5": "Opus 5.5",
  "claude-sonnet-5-5": "Sonnet 5.5",
  "claude-haiku-5-5": "Haiku 5.5",
  "claude-fable-5-2": "Fable 5.2",
  "claude-mythos-5-2": "Mythos 5.2",
};

const FAMILIES: readonly ModelFamily[] = ["opus", "sonnet", "haiku", "fable", "mythos"];

function capitalize(word: string): string {
  return word.charAt(0).toUpperCase() + word.slice(1);
}

/** `claude-sonnet-4-6[1m]` → `claude-sonnet-4-6`; `…-20251001` dates dropped. */
function canonicalClaudeId(id: string): string {
  return id.replace(/\[[^\]]*\]$/, "").replace(/-\d{8}$/, "");
}

export function modelFamily(id: string | null | undefined): ModelFamily {
  const lower = canonicalClaudeId((id ?? "").trim().toLowerCase());
  return FAMILIES.find((family) => lower === family || lower.includes(`-${family}-`) || lower.startsWith(`${family}-`) || lower.endsWith(`-${family}`)) ?? "other";
}

/**
 * The chip label for a model id.
 * - Known concrete Claude ids use their product name (`Opus 5.5`).
 * - Other concrete Claude ids are named from the id
 *   (`claude-opus-4-8` → `Opus 4.8`).
 * - A bare alias (`sonnet`) is named by family only: the alias says nothing
 *   reliable about the version, and the concrete id replaces it as soon as
 *   the subagent's first message reports one.
 * - Anything else (`gpt-5.5`) is shown as it came.
 */
export function subagentModelLabel(id: string): string {
  const trimmed = id.trim();
  const canonical = canonicalClaudeId(trimmed.toLowerCase());
  const known = CLAUDE_MODEL_NAMES[canonical];
  if (known) return known;
  if ((FAMILIES as readonly string[]).includes(canonical)) return capitalize(canonical);
  const match = /^claude-(opus|sonnet|haiku|fable|mythos)-(\d+)(?:-(\d+))?$/.exec(canonical);
  if (match) {
    const [, family, major, minor] = match;
    return `${capitalize(family)} ${minor ? `${major}.${minor}` : major}`;
  }
  return trimmed;
}

/** Families compared loosely: `sonnet` and `claude-sonnet-5-5` match. */
export function sameModelFamily(a: string | null | undefined, b: string | null | undefined): boolean {
  if (!a || !b) return false;
  const fa = modelFamily(a);
  return fa !== "other" ? fa === modelFamily(b) : a.trim().toLowerCase() === b.trim().toLowerCase();
}

/**
 * Attribution once the subagent's own messages report the model they ran on.
 * The observed id always wins for display. When the backend could only say
 * "inherited" but the subagent ran on a different family than the parent,
 * the model must have come from the agent's built-in definition (built-in
 * agents have no file to read), so the source becomes "definition".
 */
export function refineSubagentModel(
  resolved: { model: string; source: SubagentModelSource } | null,
  observedModel: string | null,
  parentObservedModel: string | null,
): { model: string; source: SubagentModelSource } | null {
  if (!observedModel) return resolved;
  if (!resolved) {
    // Nothing named a model and none was inherited that we know of.
    return {
      model: observedModel,
      source:
        parentObservedModel && !sameModelFamily(observedModel, parentObservedModel)
          ? "definition"
          : "parent",
    };
  }
  if (
    resolved.source === "parent" &&
    !sameModelFamily(observedModel, resolved.model) &&
    !(parentObservedModel && sameModelFamily(observedModel, parentObservedModel))
  ) {
    return { model: observedModel, source: "definition" };
  }
  return { model: observedModel, source: resolved.source };
}

/** Solid chip: chosen for this agent. Dashed: inherited. */
export function isInheritedModel(source: SubagentModelSource | null | undefined): boolean {
  return source === "parent";
}
