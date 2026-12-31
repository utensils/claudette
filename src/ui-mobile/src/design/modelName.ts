/**
 * Display rules for a model id, ported from the desktop's
 * `src/ui/src/utils/subagentModel.ts` (the parts a chip needs). Nothing here
 * guesses a model: an id with no known name is shown as it came.
 */

/** Which rule chose the model; mirrors `SubagentModelSource` on the desktop. */
export type ModelSource = "input" | "definition" | "parent" | "provider";

/** Swatch family. */
export type ModelFamily = "opus" | "sonnet" | "haiku" | "fable" | "mythos" | "other";

const CLAUDE_MODEL_NAMES: Readonly<Record<string, string>> = {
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

/** `claude-sonnet-4-6[1m]` becomes `claude-sonnet-4-6`; `-20251001` dates drop. */
function canonicalClaudeId(id: string): string {
  return id.replace(/\[[^\]]*\]$/, "").replace(/-\d{8}$/, "");
}

export function modelFamily(id: string | null | undefined): ModelFamily {
  const lower = canonicalClaudeId((id ?? "").trim().toLowerCase());
  return (
    FAMILIES.find(
      (family) =>
        lower === family ||
        lower.includes(`-${family}-`) ||
        lower.startsWith(`${family}-`) ||
        lower.endsWith(`-${family}`),
    ) ?? "other"
  );
}

/** The chip label: a known product name, a name derived from a concrete
 *  Claude id, a bare family alias capitalized, or the id as it came. */
export function modelLabel(id: string): string {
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

/** Solid chip: chosen for this agent. Dashed: inherited from the parent. */
export function isInheritedModel(source: ModelSource | null | undefined): boolean {
  return source === "parent";
}
