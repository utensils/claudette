// Pure helpers for the recipe editor: the edits it makes, how an issue maps to
// a field, and the `.claudette.json` text. No React, no IPC.
import {
  FINDING_PRIORITIES,
  STOP_RULES,
  type FindingPriority,
  type PromptSource,
  type Recipe,
  type RecipeAgent,
  type RecipeIssue,
  type RecipeMerge,
  type RecipeRole,
  type ReviewLoop,
  type RoleKind,
} from "../../../types/factory";
import type { DescribeCatalog, ReviewPatch } from "../../../types/factoryRecipe";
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

/** The only level a lead runs at (D40); a recipe that names another fails validation. */
export const LEAD_PERMISSION = "full";

/** Whether a lead role's stored permission is one core accepts: unset (the default, full) or full. */
export function leadPermissionOk(permission: string): boolean {
  return permission === "" || permission === LEAD_PERMISSION;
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

/**
 * An agent with the option applied; effort is kept only when the new model supports that level.
 * Fields the picker does not own (a reviewer's own `prompt`) are kept.
 */
export function applyModelOption(
  agent: RecipeAgent,
  key: string,
  options: readonly ModelOption[],
): RecipeAgent {
  const owned = agent.prompt ? { prompt: agent.prompt } : {};
  if (key === "") return { ...emptyAgent(), ...owned };
  const option = options.find((o) => o.key === key);
  if (!option) return agent;
  if (option.model === "") return { backend_id: option.backend_id, model: null, effort: null, ...owned };
  const levels = getReasoningLevels(option.model, reasoningVariantForModel(option.entry ?? undefined));
  const effort = agent.effort && levels.some((l) => l.id === agent.effort) ? agent.effort : null;
  return { backend_id: option.backend_id, model: option.model, effort, ...owned };
}

/** The effort levels the agent's model offers, from the composer's own list. Empty without a known model. */
export function effortLevels(agent: RecipeAgent, registry: readonly Model[]) {
  const entry = agentModel(agent, registry);
  if (!entry) return [];
  return getReasoningLevels(entry.id, reasoningVariantForModel(entry));
}

// ----- review panel: one reviewer per agent harness -----

/** The harness of the curated Claude Code models, which carry none (`getHarnessForModel`). */
export const CLAUDE_CODE_HARNESS = "claude_code";

const backendOf = (m: Model) => m.providerId ?? "anthropic";
const harnessOf = (m: Model) => m.runtimeHarness ?? CLAUDE_CODE_HARNESS;

/**
 * The harness an agent runs on, from the registry: its backend's, where "app
 * default" means `defaultBackendId`. `null` when the registry does not list
 * that backend, so the harness is not known.
 */
export function agentHarness(
  agent: RecipeAgent,
  registry: readonly Model[],
  defaultBackendId: string,
): string | null {
  const backend = agent.backend_id || (agent.model ? "anthropic" : defaultBackendId);
  const entry = registry.find((m) => backendOf(m) === backend);
  return entry ? harnessOf(entry) : null;
}

export interface HarnessChoice {
  harness: string;
  /** The reviewer the one-step setup adds for this harness. */
  agent: RecipeAgent;
}

/**
 * One reviewer per distinct harness the registry offers, in the model
 * picker's order. Several backends can share a harness (every backend that
 * runs through Claude Code does), and those count once. The model is the
 * first one the picker lists for the harness outside its "More" list: the
 * picker leads with a backend's current, strongest models.
 */
export function harnessChoices(registry: readonly Model[]): HarnessChoice[] {
  const byHarness = new Map<string, Model>();
  for (const m of registry) {
    const harness = harnessOf(m);
    const have = byHarness.get(harness);
    if (!have || (have.legacy && !m.legacy)) byHarness.set(harness, m);
  }
  return [...byHarness.entries()].map(([harness, m]) => ({
    harness,
    agent: { backend_id: backendOf(m), model: m.id, effort: null },
  }));
}

export type PerHarnessBlock = "one_harness" | "all_covered";

export interface PerHarnessPlan {
  /** The role after "Add a reviewer for each agent harness". */
  role: RecipeRole;
  /** How many reviewers it adds. */
  added: number;
  /** Why the action has nothing to do, if it has not. */
  blocked: PerHarnessBlock | null;
  /** The harnesses the registry offers. */
  harnesses: string[];
}

/**
 * "Add a reviewer for each agent harness": the role with one more reviewer
 * for every harness none of its reviewers runs on yet, and a merge step.
 * Reviewers already there are kept as they are and in place. With a single
 * harness there is no second kind of reviewer to add (`one_harness`).
 */
export function addReviewerPerHarness(
  role: RecipeRole,
  registry: readonly Model[],
  defaultBackendId: string,
): PerHarnessPlan {
  const choices = harnessChoices(registry);
  const harnesses = choices.map((c) => c.harness);
  if (choices.length < 2) return { role, added: 0, blocked: "one_harness", harnesses };
  const covered = new Set(role.agents.map((a) => agentHarness(a, registry, defaultBackendId)));
  const missing = choices.filter((c) => !covered.has(c.harness));
  const agents = [...role.agents, ...missing.map((c) => c.agent)];
  const merge = role.merge ?? (agents.length > 1 ? newMerge() : null);
  if (missing.length === 0 && merge === role.merge) {
    return { role, added: 0, blocked: "all_covered", harnesses };
  }
  return { role: { ...role, agents, merge }, added: missing.length, blocked: null, harnesses };
}

/** Backend and model as two reviewers must differ in to be independent reads. */
function sameReadKey(agent: RecipeAgent, defaultBackendId: string): string {
  if (!agent.backend_id && !agent.model) return "";
  return `${agent.backend_id || (agent.model ? "anthropic" : defaultBackendId)}${SEP}${agent.model ?? ""}`;
}

export interface ReviewPanelState {
  reviewers: number;
  /** Distinct harnesses among the reviewers; reviewers whose harness is not known count as one more. */
  harnesses: number;
  /** The harness of each reviewer, in order; `null` when not known. */
  harnessOf: (string | null)[];
  /** Groups of reviewers (1-based positions) on the same backend and model. */
  sameRead: number[][];
}

/** What the line under a review role's agents says, and which reviewers are not independent reads. */
export function reviewPanelState(
  role: RecipeRole,
  registry: readonly Model[],
  defaultBackendId: string,
): ReviewPanelState {
  const harnessOfAgent = role.agents.map((a) => agentHarness(a, registry, defaultBackendId));
  const known = new Set(harnessOfAgent.filter((h): h is string => h !== null));
  const byRead = new Map<string, number[]>();
  role.agents.forEach((a, i) => {
    const key = sameReadKey(a, defaultBackendId);
    byRead.set(key, [...(byRead.get(key) ?? []), i + 1]);
  });
  return {
    reviewers: role.agents.length,
    harnesses: known.size + (harnessOfAgent.includes(null) ? 1 : 0),
    harnessOf: harnessOfAgent,
    sameRead: [...byRead.values()].filter((group) => group.length > 1),
  };
}

/** "Backend · model" of an agent as the model picker names it; `appDefault` for an unset agent. */
export function agentDisplay(
  agent: RecipeAgent,
  options: readonly ModelOption[],
  appDefault: string,
): string {
  const key = agentKey(agent);
  if (key === "") return appDefault;
  const option = options.find((o) => o.key === key);
  if (option) return `${option.group} · ${option.label}`;
  return [agent.backend_id, agent.model].filter(Boolean).join(" / ");
}

// ----- issues -----

export type IssueField =
  | "recipe"
  | "id"
  | "agents"
  | "merge"
  | "permission"
  | "prompt"
  | "timeout"
  | "loop";

export { blockingIssues, isWarningIssue } from "./recipeIssues";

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
    case "lead_permission_not_full":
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
    case "review_loop_on_non_review_role":
    case "auto_rounds_out_of_range":
    case "empty_blocking":
    case "unknown_loop_value":
    case "review_overrides_recipe":
    case "fix_without_loop":
      return { role: issue.role, fields: ["loop"] };
    case "reviewer_prompt_on_non_review_role":
    case "prompt_on_fallback_or_merge_agent":
    case "unknown_reviewer_builtin":
    case "unknown_reviewer_skill":
    case "unknown_reviewer_command":
      return { role: issue.role, fields: ["agents"] };
    case "command_prompt_not_native":
      return { role: issue.role, fields: issue.reviewer === undefined ? ["merge"] : ["agents"] };
    default:
      return { role: null, fields: ["recipe"] };
  }
}

/** The index of the first review role: where a review setup lands (`apply_patch`). */
export function reviewRoleIndex(recipe: Recipe): number {
  return recipe.roles.findIndex((r) => r.kind === "review");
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

// ----- review setup: reviewers, merge and loop, one code path -----

/** `ReviewLoop::default()`: what "Use a review loop" starts from. */
export function defaultReviewLoop(): ReviewLoop {
  return {
    auto_rounds: 1,
    then: "ask",
    blocking: ["P0", "P1"],
    rereview: "delta",
    stop_early: [...STOP_RULES],
    fix: "same_session",
    applies_to: "every_task",
  };
}

/** The timeout a review role added by a setup gets (`DEFAULT_REVIEW_TIMEOUT_MINUTES`). */
const DEFAULT_REVIEW_TIMEOUT_MINUTES = 20;

/**
 * What a review setup changes on the recipe's review role. `undefined` leaves
 * a part alone; `review_loop: null` removes the loop (today's one review round
 * and one fix round). Both the structured controls and "Describe it" apply
 * their edit through [`applyReviewSetup`].
 */
export interface ReviewSetup {
  agents?: RecipeAgent[];
  merge_agent?: RecipeAgent;
  merge_prompt?: PromptSource;
  review_loop?: ReviewLoop | null;
}

/** A backend-normalized patch as a setup: empty or null parts leave the role alone. */
export function setupFromPatch(patch: ReviewPatch): ReviewSetup {
  return {
    ...(patch.agents.length > 0 ? { agents: patch.agents } : {}),
    ...(patch.merge_agent ? { merge_agent: patch.merge_agent } : {}),
    ...(patch.merge_prompt ? { merge_prompt: patch.merge_prompt } : {}),
    ...(patch.review_loop ? { review_loop: patch.review_loop } : {}),
  };
}

/**
 * `recipe` with the setup folded into its first review role (`apply_patch` in
 * core), adding a review role when it has none. Only the parts the setup names
 * change; every other field of the role is kept.
 */
export function applyReviewSetup(recipe: Recipe, setup: ReviewSetup): Recipe {
  let roles = recipe.roles;
  let index = reviewRoleIndex(recipe);
  if (index < 0) {
    const added: RecipeRole = {
      ...newRole("review", "Review", recipe.roles),
      id: uniqueRoleId("review", recipe.roles.map((r) => r.id)),
      permission: "review",
      timeout_minutes: DEFAULT_REVIEW_TIMEOUT_MINUTES,
      use_when: "Every change.",
    };
    roles = [...roles, added];
    index = roles.length - 1;
  }
  const role = roles[index];
  const next: RecipeRole = { ...role };
  if (setup.agents) next.agents = setup.agents;
  if (setup.merge_agent || setup.merge_prompt) {
    const merge = role.merge ?? newMerge();
    next.merge = {
      agent: setup.merge_agent ?? merge.agent,
      prompt: setup.merge_prompt ?? merge.prompt,
    };
  }
  if (setup.review_loop === null) delete next.review_loop;
  else if (setup.review_loop) next.review_loop = setup.review_loop;
  return { ...recipe, roles: roles.map((r, i) => (i === index ? next : r)) };
}

/** A pending patch with the owner's answers to "Describe it"'s open questions folded into its loop. */
export function answerQuestions(patch: ReviewPatch, answers: Readonly<Record<string, string>>): ReviewPatch {
  const loop = patch.review_loop;
  if (!loop) return patch;
  const next: ReviewLoop = { ...loop };
  for (const [field, value] of Object.entries(answers)) {
    switch (field) {
      case "auto_rounds": {
        const n = Number(value);
        if (Number.isInteger(n)) next.auto_rounds = n;
        break;
      }
      case "then":
        next.then = value as ReviewLoop["then"];
        break;
      case "rereview":
        next.rereview = value as ReviewLoop["rereview"];
        break;
      case "blocking": {
        const list = value
          .split(",")
          .map((p) => p.trim().toUpperCase())
          .filter((p): p is FindingPriority => (FINDING_PRIORITIES as readonly string[]).includes(p));
        if (list.length > 0) next.blocking = list;
        break;
      }
    }
  }
  return { ...patch, review_loop: next };
}

// ----- review shorthand (`.claudette.json`'s `factory.review`) -----

const THEN_SHORTHAND: Record<string, string> = {
  ask: "ask_each_round",
  stop: "stop_and_ask",
  continue: "accept",
};

type Json = Record<string, unknown>;

function shorthandPrompt(p: PromptSource | undefined): Json | undefined {
  if (!p) return undefined;
  const out: Json = {};
  if (set(p.skill)) out.skill = p.skill;
  if (set(p.command)) out.command = `/${p.command.replace(/^\/+/, "")}`;
  if (set(p.inline)) out.inline = p.inline;
  if (set(p.builtin)) out.builtin = p.builtin === "reviewer" ? "review" : p.builtin;
  if (set(p.append)) out.append = p.append;
  return Object.keys(out).length > 0 ? out : undefined;
}

function shorthandMember(agent: RecipeAgent, prompt: PromptSource | undefined): Json {
  const out: Json = {};
  if (agent.backend_id) out.agent = agent.backend_id === "anthropic" ? "claude-code" : agent.backend_id;
  if (agent.model) out.model = agent.model;
  if (agent.effort) out.effort = agent.effort;
  const written = shorthandPrompt(prompt);
  if (written) out.prompt = written;
  return out;
}

/**
 * The review role as the shorthand `.claudette.json` reads (the shape the
 * review-loop board shows): the inverse of core's `normalize` for what the
 * editor produces. `fix` sits beside the loop, not inside it.
 */
export function reviewShorthand(role: RecipeRole): Json {
  const out: Json = {
    reviewers: role.agents.map((a) => shorthandMember(a, a.prompt)),
  };
  if (role.merge) out.merge = shorthandMember(role.merge.agent, role.merge.prompt);
  const loop = role.review_loop;
  if (loop) {
    out.fix = loop.fix;
    const l: Json = {
      auto_rounds: loop.auto_rounds,
      then: THEN_SHORTHAND[loop.then] ?? loop.then,
      blocking: loop.blocking,
      rereview: loop.rereview,
      stop_early: loop.stop_early,
    };
    if (loop.applies_to !== "every_task") l.applies_to = loop.applies_to;
    if (loop.described_as) l.described_as = loop.described_as;
    out.loop = l;
  }
  return out;
}

/** The text to commit for the repository's review setup, or `null` when the recipe has no review role. */
export function claudetteReviewJson(recipe: Recipe): string | null {
  const index = reviewRoleIndex(recipe);
  if (index < 0) return null;
  return JSON.stringify({ factory: { review: reviewShorthand(recipe.roles[index]) } }, null, 2);
}

// ----- per-reviewer prompt -----

/** `agent` with its own prompt set; the default mode with nothing chosen leaves no `prompt` key. */
export function withReviewerPrompt(agent: RecipeAgent, prompt: PromptSource): RecipeAgent {
  const { prompt: _previous, ...rest } = agent;
  void _previous;
  return promptMode(prompt) === "default" && !set(prompt.append) ? rest : { ...rest, prompt };
}

/** The backends "Describe it" may recognise by id or label: the ones the model registry offers. */
export function describeCatalog(registry: readonly Model[]): DescribeCatalog {
  const seen = new Map<string, string>();
  for (const m of registry) {
    const id = m.providerId ?? "anthropic";
    if (!seen.has(id)) seen.set(id, m.providerLabel ?? m.group);
  }
  return { backends: [...seen.entries()].map(([id, label]) => ({ id, label })) };
}
