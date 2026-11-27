// Pure helpers for the recipe editor: the edits it makes, how an issue maps to
// a field, and the `.claudette.json` text. No React, no IPC.
import type {
  PromptSource,
  Recipe,
  RecipeAgent,
  RecipeIssue,
  RecipeMerge,
  RecipeRole,
  RoleKind,
} from "../../../types/factory";
import type { Model } from "../../chat/modelRegistry";
import { getReasoningLevels, reasoningVariantForModel } from "../../chat/reasoningControls";

/** The permission levels a non-review role may pick. `""` means the kind's default. */
export const ROLE_PERMISSIONS = ["readonly", "standard", "full"] as const;

/** Role kinds the editor can add. A recipe has one lead; merge runs belong to a review role. */
export const ADDABLE_KINDS = ["implement", "review", "fix"] as const satisfies readonly RoleKind[];
export type AddableKind = (typeof ADDABLE_KINDS)[number];

/** The `builtin:` prefix of an `append` that appends a built-in brief. */
export const APPEND_BUILTIN_PREFIX = "builtin:";

export function isReviewKind(kind: RoleKind): boolean {
  return kind === "review" || kind === "merge_review";
}

export function emptyAgent(): RecipeAgent {
  return { backend_id: null, model: null, effort: null };
}

export function emptyPrompt(): PromptSource {
  return { skill: null, command: null, inline: null, builtin: null, append: null };
}

/** The level a role of this kind runs at when its recipe names none (`recipe::default_permission`). */
export function defaultPermission(kind: RoleKind): "review" | "full" {
  return isReviewKind(kind) ? "review" : "full";
}

// ----- roles -----

const slug = (text: string) =>
  text
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");

/** `base` made unique among `taken` by a numeric suffix. */
export function uniqueRoleId(base: string, taken: readonly string[]): string {
  const root = slug(base) || "role";
  if (!taken.includes(root)) return root;
  for (let n = 2; ; n += 1) {
    const candidate = `${root}-${n}`;
    if (!taken.includes(candidate)) return candidate;
  }
}

/** A new role of `kind` with one default agent and the kind's default prompt. */
export function newRole(kind: AddableKind, label: string, existing: readonly RecipeRole[]): RecipeRole {
  return {
    id: uniqueRoleId(kind, existing.map((r) => r.id)),
    kind,
    label,
    agents: [emptyAgent()],
    merge: null,
    prompt: emptyPrompt(),
    permission: "",
    timeout_minutes: null,
    fallback: [],
    use_when: "",
  };
}

export function updateRole(recipe: Recipe, index: number, patch: Partial<RecipeRole>): Recipe {
  return {
    ...recipe,
    roles: recipe.roles.map((r, i) => (i === index ? { ...r, ...patch } : r)),
  };
}

export function newMerge(): RecipeMerge {
  return { agent: emptyAgent(), prompt: emptyPrompt() };
}

// ----- prompt source -----

export type PromptMode = "default" | "builtin" | "skill" | "command" | "inline";
export const PROMPT_MODES: readonly PromptMode[] = ["default", "builtin", "skill", "command", "inline"];

const set = (value: string | null | undefined): value is string =>
  typeof value === "string" && value.trim() !== "";

/**
 * Which source a prompt uses. Core takes the first non-blank of inline,
 * skill, command, builtin. A source whose text is still empty (`""`, not
 * `null`) is how the editor keeps a just-picked source on screen; core reads
 * it as unset.
 */
export function promptMode(p: PromptSource): PromptMode {
  const sources: [PromptMode, string | null | undefined][] = [
    ["inline", p.inline],
    ["skill", p.skill],
    ["command", p.command],
    ["builtin", p.builtin],
  ];
  const filled = sources.find(([, v]) => set(v));
  if (filled) return filled[0];
  const picked = sources.find(([, v]) => typeof v === "string");
  return picked ? picked[0] : "default";
}

/** Switch source: the other three sources are cleared (they would otherwise win or be dead), `append` is kept. */
export function setPromptMode(p: PromptSource, mode: PromptMode): PromptSource {
  const next: PromptSource = { ...emptyPrompt(), append: p.append };
  switch (mode) {
    case "builtin":
      next.builtin = "";
      break;
    case "skill":
      next.skill = "";
      break;
    case "command":
      next.command = "";
      break;
    case "inline":
      next.inline = "";
      break;
    case "default":
      break;
  }
  return next;
}

/** The text of the active source field (`""` for the default). */
export function promptValue(p: PromptSource): string {
  switch (promptMode(p)) {
    case "inline":
      return p.inline ?? "";
    case "skill":
      return p.skill ?? "";
    case "command":
      return p.command ?? "";
    case "builtin":
      return p.builtin ?? "";
    default:
      return "";
  }
}

/** Set the active source field. A blank value keeps the mode (as `""`) so the field stays on screen. */
export function setPromptValue(p: PromptSource, mode: PromptMode, value: string): PromptSource {
  const next = setPromptMode(p, mode);
  switch (mode) {
    case "builtin":
      return { ...next, builtin: value };
    case "skill":
      return { ...next, skill: value };
    case "command":
      return { ...next, command: value };
    case "inline":
      return { ...next, inline: value };
    default:
      return next;
  }
}

// ----- agents -----

const SEP = "::";

/** The `<select>` value of an agent's backend and model; `""` is "app default". */
export function agentKey(agent: RecipeAgent): string {
  if (!agent.backend_id && !agent.model) return "";
  return `${agent.backend_id ?? ""}${SEP}${agent.model ?? ""}`;
}

export interface ModelOption {
  key: string;
  label: string;
  group: string;
  backend_id: string;
  model: string;
  /** Whether the registry offers it; an agent already in the recipe may not be. */
  available: boolean;
  entry: Model | null;
}

/**
 * One option per model the composer's model picker offers, in its order, from
 * the live registry, each backend led by a "default model" option (an agent
 * can name a backend and leave the model to it).
 */
export function modelOptions(registry: readonly Model[], defaultModelLabel: string): ModelOption[] {
  const out: ModelOption[] = [];
  const seen = new Set<string>();
  for (const m of registry) {
    const backend_id = m.providerId ?? "anthropic";
    const group = m.providerLabel ?? m.group;
    if (!seen.has(backend_id)) {
      seen.add(backend_id);
      out.push({
        key: `${backend_id}${SEP}`,
        label: defaultModelLabel,
        group,
        backend_id,
        model: "",
        available: true,
        entry: null,
      });
    }
    out.push({
      key: `${backend_id}${SEP}${m.id}`,
      label: m.label,
      group,
      backend_id,
      model: m.id,
      available: true,
      entry: m,
    });
  }
  return out;
}

/** The registry entry an agent points at, if the registry has one. */
export function agentModel(agent: RecipeAgent, registry: readonly Model[]): Model | null {
  if (!agent.model) return null;
  const backend = agent.backend_id || "anthropic";
  return (
    registry.find((m) => m.id === agent.model && (m.providerId ?? "anthropic") === backend) ?? null
  );
}

/** An agent with the option applied; effort is kept only when the new model supports that level. */
export function applyModelOption(
  agent: RecipeAgent,
  key: string,
  options: readonly ModelOption[],
): RecipeAgent {
  if (key === "") return emptyAgent();
  const option = options.find((o) => o.key === key);
  if (!option) return agent;
  if (option.model === "") return { backend_id: option.backend_id, model: null, effort: null };
  const levels = getReasoningLevels(option.model, reasoningVariantForModel(option.entry ?? undefined));
  const effort = agent.effort && levels.some((l) => l.id === agent.effort) ? agent.effort : null;
  return { backend_id: option.backend_id, model: option.model, effort };
}

/** The effort levels the agent's model offers, from the composer's own list. Empty without a known model. */
export function effortLevels(agent: RecipeAgent, registry: readonly Model[]) {
  const entry = agentModel(agent, registry);
  if (!entry) return [];
  return getReasoningLevels(entry.id, reasoningVariantForModel(entry));
}

// ----- issues -----

export type IssueField = "recipe" | "id" | "agents" | "merge" | "permission" | "prompt" | "timeout";

/** The role id and fields of `issue`, as the editor shows it. */
export function issueTargets(
  issue: RecipeIssue,
  recipe: Recipe,
): { role: string | null; fields: IssueField[] } {
  switch (issue.issue) {
    case "no_lead_role":
      return { role: null, fields: ["recipe"] };
    case "duplicate_role_id":
      return { role: issue.role, fields: ["id"] };
    case "no_agents":
    case "multiple_agents_on_non_review_role":
      return { role: issue.role, fields: ["agents"] };
    case "missing_merge":
      return { role: issue.role, fields: ["merge"] };
    case "unknown_permission":
      return { role: issue.role, fields: ["permission"] };
    case "zero_timeout":
      return { role: issue.role, fields: ["timeout"] };
    case "unknown_builtin": {
      const role = recipe.roles.find((r) => r.id === issue.role);
      const names = (p: PromptSource | undefined) =>
        !!p &&
        issue.name !== "" &&
        (p.builtin === issue.name || p.append === `${APPEND_BUILTIN_PREFIX}${issue.name}`);
      const fields: IssueField[] = [];
      if (names(role?.prompt)) fields.push("prompt");
      if (names(role?.merge?.prompt)) fields.push("merge");
      return { role: issue.role, fields: fields.length > 0 ? fields : ["prompt"] };
    }
    default:
      return { role: null, fields: ["recipe"] };
  }
}

/** The issues that concern `field` of the role with id `roleId` (`null`: the recipe as a whole). */
export function issuesForField(
  issues: readonly RecipeIssue[],
  recipe: Recipe,
  roleId: string | null,
  field: IssueField,
): RecipeIssue[] {
  return issues.filter((issue) => {
    const target = issueTargets(issue, recipe);
    return target.role === roleId && target.fields.includes(field);
  });
}

// ----- `.claudette.json` and comparison -----

/**
 * The text to commit as the repository's default recipe: the
 * `"factory": { "recipe": … }` key of `.claudette.json`, which
 * `config::load_config` reads (D7).
 */
export function claudetteJson(recipe: Recipe): string {
  return JSON.stringify({ factory: { recipe } }, null, 2);
}

function canonical(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonical);
  if (value && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value as Record<string, unknown>)
        .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([k, v]) => [k, canonical(v)]),
    );
  }
  return value;
}

/** Whether two recipes are the same, whatever the key order. */
export function sameRecipe(a: Recipe, b: Recipe): boolean {
  return JSON.stringify(canonical(a)) === JSON.stringify(canonical(b));
}

/** A deep copy that edits cannot reach through. */
export function cloneRecipe(recipe: Recipe): Recipe {
  return JSON.parse(JSON.stringify(recipe)) as Recipe;
}

/** `minutes` from the text of a number field: blank is unset, anything else is a whole number or `NaN` → unset. */
export function parseTimeout(text: string): number | null {
  const n = Number(text);
  if (text.trim() === "" || !Number.isFinite(n)) return null;
  return Math.max(0, Math.trunc(n));
}
