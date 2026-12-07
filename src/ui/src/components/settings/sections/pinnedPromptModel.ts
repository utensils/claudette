// Pure helpers for the Pinned prompts page: slot labels, grouping, summaries,
// tri-state encoding and editor-draft validation. No React, no store.
import type {
  PinnedPrompt,
  PinnedPromptLaunch,
  PinnedPromptToggleOverride,
  PinnedPromptToggleOverrides,
} from "../../../services/tauri";
import { mergePinnedPrompts } from "../../../stores/slices/pinnedPromptsSlice";
import { MAX_PINNED_PROMPT_PILLS, pinnedPromptBehaviour } from "../../chat/pinnedPromptPills";

/**
 * How many pinned prompts show as pills above the composer; the rest sit under
 * "More". Shared with the composer's pill bar so both agree on the slots.
 */
export const PILL_COUNT = MAX_PINNED_PROMPT_PILLS;

export type PromptBehaviour = "insert" | "send" | "new-chat";

/** Same rule as the composer's pill; re-exported so the two never drift. */
export const behaviourOf: (p: Pick<PinnedPrompt, "new_session" | "auto_send">) => PromptBehaviour =
  pinnedPromptBehaviour;

export interface PinnedListEntry {
  prompt: PinnedPrompt;
  scope: "repo" | "global";
  /** 1..PILL_COUNT for a pill, 0 for "More", null when shadowed (no slot). */
  slot: number | null;
  /** A global prompt hidden because the repository has one with the same name. */
  shadowed: boolean;
}

/**
 * Entries in the order the composer shows them: repository prompts first,
 * then globals not shadowed by a repository prompt. Shadowed globals follow
 * with no slot. Without a repository only globals are listed.
 */
export function buildPinnedList(
  repoPrompts: readonly PinnedPrompt[],
  globalPrompts: readonly PinnedPrompt[],
  repoId: string | null,
): PinnedListEntry[] {
  const merged = mergePinnedPrompts(repoPrompts, globalPrompts, repoId);
  const repoIds = new Set(repoPrompts.map((p) => p.id));
  const entries: PinnedListEntry[] = merged.map((prompt, i) => ({
    prompt,
    scope: repoId && repoIds.has(prompt.id) ? "repo" : "global",
    slot: i < PILL_COUNT ? i + 1 : 0,
    shadowed: false,
  }));
  if (repoId) {
    const shown = new Set(merged.map((p) => p.id));
    for (const g of globalPrompts) {
      if (!shown.has(g.id)) entries.push({ prompt: g, scope: "global", slot: null, shadowed: true });
    }
  }
  return entries;
}

export type ListHead = "repo" | "global" | "more" | "shadowed";

/** Heading shown above entry `i`, if any: scope changes and the More cut. */
export function headBefore(entries: readonly PinnedListEntry[], i: number, hasRepoScope: boolean): ListHead | null {
  const e = entries[i];
  if (e.shadowed) return entries[i - 1] && !entries[i - 1].shadowed ? "shadowed" : null;
  if (e.slot === 0 && (i === 0 || entries[i - 1].slot !== 0)) return "more";
  if (!hasRepoScope) return null;
  if (i === 0 || entries[i - 1].scope !== e.scope || entries[i - 1].shadowed) return e.scope;
  return null;
}

/** Prompts of one scope, in stored order, for reorder maths. */
export function moveWithinScope(
  scopePrompts: readonly PinnedPrompt[],
  id: number,
  toIndex: number,
): PinnedPrompt[] | null {
  const from = scopePrompts.findIndex((p) => p.id === id);
  if (from < 0 || toIndex < 0 || toIndex >= scopePrompts.length || from === toIndex) return null;
  const next = [...scopePrompts];
  const [moved] = next.splice(from, 1);
  next.splice(toIndex, 0, moved);
  return next;
}

// ---- Tri-state ------------------------------------------------------------

export type TriKey = "inherit" | "on" | "off";

export function encodeTri(v: PinnedPromptToggleOverride): TriKey {
  if (v === null) return "inherit";
  return v ? "on" : "off";
}

export function decodeTri(k: TriKey): PinnedPromptToggleOverride {
  if (k === "inherit") return null;
  return k === "on";
}

// ---- Editor draft ----------------------------------------------------------

/** Every field the editor changes. Mirrors what create/update persist. */
export interface PromptFields {
  display_name: string;
  prompt: string;
  auto_send: boolean;
  new_session: boolean;
  model: string | null;
  model_provider: string | null;
  plan_mode: PinnedPromptToggleOverride;
  fast_mode: PinnedPromptToggleOverride;
  thinking_enabled: PinnedPromptToggleOverride;
  chrome_enabled: PinnedPromptToggleOverride;
}

export const EMPTY_FIELDS: PromptFields = {
  display_name: "",
  prompt: "",
  auto_send: false,
  new_session: false,
  model: null,
  model_provider: null,
  plan_mode: null,
  fast_mode: null,
  thinking_enabled: null,
  chrome_enabled: null,
};

export function fieldsOf(p: PinnedPrompt): PromptFields {
  return {
    display_name: p.display_name,
    prompt: p.prompt,
    auto_send: p.auto_send,
    new_session: p.new_session,
    model: p.model,
    model_provider: p.model_provider,
    plan_mode: p.plan_mode,
    fast_mode: p.fast_mode,
    thinking_enabled: p.thinking_enabled,
    chrome_enabled: p.chrome_enabled,
  };
}

export function fieldsEqual(a: PromptFields, b: PromptFields): boolean {
  return (
    a.display_name.trim() === b.display_name.trim() &&
    a.prompt === b.prompt &&
    a.auto_send === b.auto_send &&
    a.new_session === b.new_session &&
    a.model === b.model &&
    a.model_provider === b.model_provider &&
    a.plan_mode === b.plan_mode &&
    a.fast_mode === b.fast_mode &&
    a.thinking_enabled === b.thinking_enabled &&
    a.chrome_enabled === b.chrome_enabled
  );
}

export function overridesOf(f: PromptFields): PinnedPromptToggleOverrides {
  return {
    planMode: f.plan_mode,
    fastMode: f.fast_mode,
    thinkingEnabled: f.thinking_enabled,
    chromeEnabled: f.chrome_enabled,
  };
}

export function launchOf(f: PromptFields): PinnedPromptLaunch {
  return { new_session: f.new_session, model: f.model, model_provider: f.model_provider };
}

export type FieldError = "name_required" | "name_unique" | "prompt_required";

/** Validation shared by save and create; null when the fields can be saved. */
export function validateFields(fields: PromptFields, otherNames: ReadonlySet<string>): FieldError | null {
  const name = fields.display_name.trim();
  if (!name) return "name_required";
  if (otherNames.has(name)) return "name_unique";
  if (!fields.prompt.trim()) return "prompt_required";
  return null;
}

/** Name for a duplicate that does not collide: "X copy", "X copy 2", ... */
export function duplicateName(base: string, taken: ReadonlySet<string>, copyLabel: (name: string) => string): string {
  const first = copyLabel(base);
  if (!taken.has(first)) return first;
  for (let n = 2; n < 1000; n += 1) {
    const candidate = `${first} ${n}`;
    if (!taken.has(candidate)) return candidate;
  }
  return `${first} ${Date.now()}`;
}
